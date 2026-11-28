//! Durable Object das metas de afiliados (instância única "global") e rotas
//! `/api/metas`. Guarda a meta e o fechamento de cada dia; o resumo é
//! calculado em `qwm_agents::metas`.

use crate::{DoSink, do_fetch, erro};
use qwm_agents::audit::{Auditor, Evento};
use qwm_agents::metas::{self, Config, Dia};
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
                Response::from_json(&json!({"config": cfg, "dias": dias}))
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

async fn estado(env: &Env) -> Result<(Option<Config>, Vec<Dia>)> {
    let mut r = do_fetch(env, "METAS", "/estado", Method::Get, None).await?;
    let v: Value = r.json().await?;
    let cfg = serde_json::from_value(v["config"].clone()).unwrap_or(None);
    let dias = serde_json::from_value(v["dias"].clone()).unwrap_or_default();
    Ok((cfg, dias))
}

/// `GET /api/metas`: meta, dias registrados e resumo do painel.
pub async fn consultar(env: &Env) -> Result<Response> {
    let (cfg, dias) = estado(env).await?;
    let hoje = metas::hoje_brasilia(Date::now().as_millis() as f64);
    let resumo = metas::resumo(cfg.as_ref(), &dias, &hoje);
    Response::from_json(&json!({"config": cfg, "dias": dias, "resumo": resumo}))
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
