//! Durable Object das metas de afiliados (instância única "global") e rotas
//! `/api/metas`. Guarda a meta e o fechamento de cada dia; o resumo é
//! calculado em `qwm_agents::metas`.

use crate::{DoSink, do_fetch, erro};
use qwm_agents::audit::{Auditor, Evento};
use qwm_agents::metas::{self, Cliques, Config, Dia};
use serde_json::{Value, json};
use worker::*;

#[durable_object]
pub struct Metas {
    state: State,
}

impl DurableObject for Metas {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let st = self.state.storage();
        match (req.method(), req.path().as_str()) {
            (Method::Get, "/estado") => {
                let cfg: Option<Config> = st.get("cfg").await?;
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("dia:"))
                    .await?;
                let mut dias: Vec<Dia> = Vec::new();
                for v in mapa.values() {
                    dias.push(serde_wasm_bindgen::from_value(v?)?);
                }
                dias.sort_by(|a, b| a.data.cmp(&b.data));
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("clq:"))
                    .await?;
                let mut cliques: Vec<Cliques> = Vec::new();
                for v in mapa.values() {
                    cliques.push(serde_wasm_bindgen::from_value(v?)?);
                }
                Response::from_json(&json!({"config": cfg, "dias": dias, "cliques": cliques}))
            }
            (Method::Post, "/clique") => {
                let c: Value = req.json().await?;
                let (Some(data), Some(oferta)) = (c["data"].as_str(), c["oferta"].as_str()) else {
                    return Ok(
                        Response::from_json(&json!({"erro": "data e oferta"}))?.with_status(400)
                    );
                };
                let chave = format!("clq:{data}");
                let mut atual: Cliques = st.get(&chave).await?.unwrap_or_else(|| Cliques {
                    data: data.to_string(),
                    ..Default::default()
                });
                atual.total += 1;
                *atual.por_oferta.entry(oferta.to_string()).or_insert(0) += 1;
                st.put(&chave, &atual).await?;
                Response::from_json(&json!({"ok": true}))
            }
            (Method::Post, "/config") => {
                let c: Config = req.json().await?;
                st.put("cfg", &c).await?;
                Response::from_json(&c)
            }
            (Method::Post, "/dia") => {
                let d: Dia = req.json().await?;
                st.put(&format!("dia:{}", d.data), &d).await?;
                Response::from_json(&d)
            }
            _ => Ok(
                Response::from_json(&json!({"erro": "rota interna desconhecida"}))?
                    .with_status(404),
            ),
        }
    }
}

type Estado = (Option<Config>, Vec<Dia>, Vec<Cliques>);

async fn estado(env: &Env) -> Result<Estado> {
    let mut r = do_fetch(env, "METAS", "/estado", Method::Get, None).await?;
    let v: Value = r.json().await?;
    let cfg = serde_json::from_value(v["config"].clone()).unwrap_or(None);
    let dias = serde_json::from_value(v["dias"].clone()).unwrap_or_default();
    let cliques = serde_json::from_value(v["cliques"].clone()).unwrap_or_default();
    Ok((cfg, dias, cliques))
}

/// `GET /api/metas`: meta, dias registrados, cliques do site e resumo do painel.
pub async fn consultar(env: &Env) -> Result<Response> {
    let (cfg, dias, cliques) = estado(env).await?;
    let hoje = metas::hoje_brasilia(Date::now().as_millis() as f64);
    let resumo = metas::resumo_com_cliques(cfg.as_ref(), &dias, &cliques, &hoje);
    Response::from_json(&json!({"config": cfg, "dias": dias, "cliques": cliques, "resumo": resumo}))
}

/// `GET /go/{id}`: registra o clique (menos robôs) e redireciona (302) para
/// o link de afiliado da oferta publicada. Público, sem token.
pub async fn ir(req: &Request, env: &Env, id: &str) -> Result<Response> {
    let valido =
        id.len() <= 20 && id.starts_with("of_") && id[3..].chars().all(|c| c.is_ascii_digit());
    if !valido {
        return erro(404, "oferta não encontrada");
    }
    let mut r = do_fetch(
        env,
        "OFERTAS",
        "/listar?status=publicada",
        Method::Get,
        None,
    )
    .await?;
    let v: Value = r.json().await?;
    let lista: Vec<qwm_agents::ofertas::Oferta> =
        serde_json::from_value(v["ofertas"].clone()).unwrap_or_default();
    let Some(destino) = qwm_agents::ofertas::destino_publico(&lista, id) else {
        // Oferta saiu do ar: manda para a vitrine em vez de um erro seco.
        return Response::redirect_with_status(
            Url::parse("https://quotewarmarket.com/#ofertas")?,
            302,
        );
    };
    let ua = req.headers().get("user-agent")?.unwrap_or_default();
    if req.method() == Method::Get && !metas::eh_robo(&ua) {
        let hoje = metas::hoje_brasilia(Date::now().as_millis() as f64);
        let body = json!({"data": hoje, "oferta": id}).to_string();
        // O clique nunca impede o redirecionamento.
        let _ = do_fetch(env, "METAS", "/clique", Method::Post, Some(body)).await;
    }
    // Os cabeçalhos de Response::redirect são imutáveis: monta a resposta à mão.
    let headers = Headers::new();
    headers.set("location", Url::parse(destino)?.as_str())?;
    headers.set("cache-control", "no-store")?;
    headers.set("referrer-policy", "strict-origin-when-cross-origin")?;
    Ok(Response::empty()?.with_status(302).with_headers(headers))
}

async fn auditar(env: &Env, detalhes: Value) -> Result<()> {
    let ev = Evento {
        tipo: "metas".into(),
        agente: "humano".into(),
        detalhes,
    };
    DoSink(env).auditar(ev).await.map_err(Error::RustError)
}

/// `POST /api/metas/config`: define a meta (PROJETADO, com quem definiu).
pub async fn definir(mut req: Request, env: &Env) -> Result<Response> {
    let Ok(c) = req.json::<Config>().await else {
        return erro(
            400,
            "corpo: { meta_pedidos_centavos, taxa_comissao_bps, inicio, prazo, definida_por }",
        );
    };
    if let Err(e) = metas::validar_config(&c) {
        return erro(400, &e);
    }
    let body = serde_json::to_string(&c).map_err(|e| Error::RustError(e.to_string()))?;
    let r = do_fetch(env, "METAS", "/config", Method::Post, Some(body)).await?;
    auditar(env, json!({"acao": "definir_meta", "config": c})).await?;
    Ok(r)
}

/// `POST /api/metas/dia`: registra (ou corrige) o fechamento de um dia.
pub async fn registrar_dia(mut req: Request, env: &Env) -> Result<Response> {
    let Ok(d) = req.json::<Dia>().await else {
        return erro(400, "corpo inválido: veja os campos do fechamento do dia");
    };
    if let Err(e) = metas::validar_dia(&d) {
        return erro(400, &e);
    }
    let body = serde_json::to_string(&d).map_err(|e| Error::RustError(e.to_string()))?;
    let r = do_fetch(env, "METAS", "/dia", Method::Post, Some(body)).await?;
    auditar(env, json!({"acao": "registrar_dia", "dia": d})).await?;
    Ok(r)
}
