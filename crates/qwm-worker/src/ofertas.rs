//! Esteira orgânica: ofertas de afiliado → revisão humana → Página do Facebook.
//!
//! - `POST /api/ofertas` cria a oferta e gera 3 variações de texto (Claude).
//! - `POST /api/ofertas/{id}/aprovar` `{ "variacao": 0|1|2, "por": "nome" }`
//! - `POST /api/ofertas/{id}/rejeitar` `{ "por": "nome" }`
//! - `GET  /api/ofertas?status=aguardando_revisao`
//! - A cada hora o cron publica a próxima aprovada, se o intervalo e o teto
//!   diário permitirem. Sem `META_PAGE_ID` + `META_PAGE_ACCESS_TOKEN` e
//!   `QWM_FB_MODO=publicar`, só simula (registra o que seria enviado).

use crate::{DoSink, FetchHttp, do_fetch, secret};
use qwm_agents::AgentConfig;
use qwm_agents::audit::{Auditor, Evento};
use qwm_agents::http::{Http, HttpRequest, Method as HMethod};
use qwm_agents::ofertas::{self as of, Oferta, OfertaIn, StatusOferta};
use serde::Deserialize;
use serde_json::{Value, json};
use worker::*;

fn var(env: &Env, nome: &str, padrao: &str) -> String {
    env.var(nome)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| padrao.to_string())
}

async fn do_json(
    env: &Env,
    path: &str,
    method: Method,
    body: Option<String>,
) -> std::result::Result<(u16, Value), String> {
    let mut r = do_fetch(env, "OFERTAS", path, method, body)
        .await
        .map_err(|e| e.to_string())?;
    let s = r.status_code();
    Ok((s, r.json().await.unwrap_or(Value::Null)))
}

pub async fn criar(mut req: Request, env: &Env) -> Result<Response> {
    let Ok(entrada) = req.json::<OfertaIn>().await else {
        return crate::erro(
            400,
            "corpo: titulo, preco_centavos, preco_antigo_centavos?, link_afiliado, imagem_url?, detalhes?",
        );
    };
    if let Err(e) = of::validar(&entrada) {
        return crate::erro(400, &e);
    }
    let Some(chave) = secret(env, "ANTHROPIC_API_KEY") else {
        return crate::erro(503, "ANTHROPIC_API_KEY não configurada");
    };
    // duplicidade antes de gastar com a IA
    let (_, dup) = do_json(
        env,
        &format!(
            "/existe?chave={}",
            urlencode(&of::chave_duplicidade(&entrada.link_afiliado))
        ),
        Method::Get,
        None,
    )
    .await
    .map_err(Error::RustError)?;
    if dup["existe"] == true {
        return crate::erro(409, "oferta com este link já cadastrada");
    }
    let cfg = AgentConfig::new(chave);
    let variacoes = match of::gerar_variacoes(&cfg, &FetchHttp, &DoSink(env), &entrada).await {
        Ok(v) => v,
        Err(e) => return crate::erro(502, &format!("não gerou o texto: {e}")),
    };
    let oferta = Oferta {
        id: String::new(),
        desconto_pct: of::desconto_pct(&entrada),
        entrada,
        variacoes,
        escolhida: None,
        status: StatusOferta::AguardandoRevisao,
        criada_em_ms: 0.0,
        aprovada_por: None,
        publicada_em_ms: None,
        id_post: None,
        erro: None,
    };
    let (s, v) = do_json(
        env,
        "/criar",
        Method::Post,
        Some(serde_json::to_string(&oferta)?),
    )
    .await
    .map_err(Error::RustError)?;
    Ok(Response::from_json(&v)?.with_status(s))
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Deserialize)]
struct DecisaoIn {
    #[serde(default)]
    variacao: Option<usize>,
    por: String,
}

pub async fn decidir(mut req: Request, env: &Env, id: &str, aprovar: bool) -> Result<Response> {
    let Ok(d) = req.json::<DecisaoIn>().await else {
        return crate::erro(400, "corpo: { \"variacao\": 0, \"por\": \"nome\" }");
    };
    if d.por.trim().is_empty() || (aprovar && d.variacao.is_none()) {
        return crate::erro(400, "informe quem decidiu e, para aprovar, a variação");
    }
    let body = json!({"aprovar": aprovar, "variacao": d.variacao, "por": d.por}).to_string();
    let (s, v) = do_json(env, &format!("/decidir/{id}"), Method::Post, Some(body))
        .await
        .map_err(Error::RustError)?;
    if s == 200 {
        let ev = Evento {
            tipo: "aprovacao".into(),
            agente: "humano".into(),
            detalhes: json!({"oferta": id, "decisao": if aprovar { "aprovada" } else { "rejeitada" }, "variacao": d.variacao, "por": d.por}),
        };
        DoSink(env).auditar(ev).await.map_err(Error::RustError)?;
    }
    Ok(Response::from_json(&v)?.with_status(s))
}

#[derive(Deserialize)]
struct ManualIn {
    por: String,
    onde: String,
}

/// Registra uma oferta aprovada que foi publicada à mão (fora da API), para a
/// esteira não publicar de novo. Fica na auditoria com quem publicou e onde.
pub async fn marcar_publicada_manual(mut req: Request, env: &Env, id: &str) -> Result<Response> {
    let Ok(m) = req.json::<ManualIn>().await else {
        return crate::erro(
            400,
            "corpo: { \"por\": \"nome\", \"onde\": \"Página/URL\" }",
        );
    };
    if m.por.trim().is_empty() || m.onde.trim().is_empty() {
        return crate::erro(400, "informe quem publicou e onde");
    }
    let (_, lista) = do_json(env, "/listar?status=aprovada", Method::Get, None)
        .await
        .map_err(Error::RustError)?;
    let aprovada = lista["ofertas"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|o| o["id"] == id);
    if !aprovada {
        return crate::erro(409, "só oferta aprovada pode ser marcada como publicada");
    }
    let body = json!({"id": id, "status": "publicada", "id_post": format!("manual: {}", m.onde), "erro": null}).to_string();
    let (s, v) = do_json(env, "/registrar_envio", Method::Post, Some(body))
        .await
        .map_err(Error::RustError)?;
    if s == 200 {
        let ev = Evento {
            tipo: "publicacao_facebook".into(),
            agente: "humano".into(),
            detalhes: json!({"acao": "publicada_manual", "oferta": id, "por": m.por, "onde": m.onde}),
        };
        DoSink(env).auditar(ev).await.map_err(Error::RustError)?;
    }
    Ok(Response::from_json(&v)?.with_status(s))
}

/// Chamado pelo cron de hora em hora: publica (ou simula) a próxima aprovada.
pub async fn publicar_proxima(env: &Env) -> std::result::Result<Value, String> {
    let intervalo: u32 = var(env, "QWM_FB_INTERVALO_MIN", "240")
        .parse()
        .unwrap_or(240);
    let max_dia: u32 = var(env, "QWM_FB_MAX_DIA", "3").parse().unwrap_or(3);
    let (_, estado) = do_json(env, "/proxima", Method::Get, None).await?;
    let agora = Date::now().as_millis() as f64;
    let ultimo = estado["ultimo_post_ms"].as_f64();
    let hoje = estado["publicadas_hoje"].as_u64().unwrap_or(0) as u32;
    if !of::pode_publicar(agora, ultimo, hoje, intervalo, max_dia) {
        return Ok(json!({"acao": "aguardando", "motivo": "intervalo mínimo ou teto diário"}));
    }
    let Ok(o) = serde_json::from_value::<Oferta>(estado["oferta"].clone()) else {
        return Ok(json!({"acao": "nada", "motivo": "nenhuma oferta aprovada na fila"}));
    };
    let texto = o
        .escolhida
        .and_then(|i| o.variacoes.get(i))
        .cloned()
        .ok_or("oferta aprovada sem variação")?;
    let modo_real = var(env, "QWM_FB_MODO", "simular") == "publicar";
    let (page, token) = (
        secret(env, "META_PAGE_ID"),
        secret(env, "META_PAGE_ACCESS_TOKEN"),
    );
    let versao = var(env, "QWM_META_GRAPH_VERSAO", "v23.0");

    let (status, id_post, erro) = match (modo_real, page, token) {
        (true, Some(page), Some(token)) => {
            let body =
                json!({"message": texto, "link": o.entrada.link_afiliado, "access_token": token})
                    .to_string();
            let r = FetchHttp
                .send(HttpRequest {
                    method: HMethod::Post,
                    url: format!("https://graph.facebook.com/{versao}/{page}/feed"),
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: Some(body),
                })
                .await;
            match r {
                Ok(r) if r.status == 200 => {
                    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
                    ("publicada", v["id"].as_str().map(str::to_string), None)
                }
                Ok(r) => (
                    "falhou",
                    None,
                    Some(format!(
                        "Meta respondeu {}: {}",
                        r.status,
                        r.body.chars().take(300).collect::<String>()
                    )),
                ),
                Err(e) => ("falhou", None, Some(e)),
            }
        }
        _ => ("simulada", None, None),
    };
    let body = json!({"id": o.id, "status": status, "id_post": id_post, "erro": erro}).to_string();
    do_json(env, "/registrar_envio", Method::Post, Some(body)).await?;
    let resumo =
        json!({"acao": status, "oferta": o.id, "id_post": id_post, "erro": erro, "texto": texto});
    DoSink(env)
        .auditar(Evento {
            tipo: "publicacao_facebook".into(),
            agente: "marketing".into(),
            detalhes: resumo.clone(),
        })
        .await?;
    Ok(resumo)
}

// ---------------- Durable Object ----------------

#[durable_object]
pub struct Ofertas {
    state: State,
}

#[derive(Deserialize)]
struct DecidirDo {
    aprovar: bool,
    variacao: Option<usize>,
    por: String,
}

#[derive(Deserialize)]
struct EnvioDo {
    id: String,
    status: String,
    id_post: Option<String>,
    erro: Option<String>,
}

fn resp(v: Value, s: u16) -> Result<Response> {
    Ok(Response::from_json(&v)?.with_status(s))
}

impl DurableObject for Ofertas {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let st = self.state.storage();
        let path = req.path();
        let agora = Date::now().as_millis() as f64;
        match (req.method(), path.as_str()) {
            (Method::Get, "/existe") => {
                let url = req.url()?;
                let c = url
                    .query_pairs()
                    .find(|(k, _)| k == "chave")
                    .map(|(_, v)| v.to_string())
                    .unwrap_or_default();
                let e: Option<String> = st.get(&format!("dup:{c}")).await?;
                resp(json!({"existe": e.is_some()}), 200)
            }
            (Method::Post, "/criar") => {
                let mut o: Oferta = req.json().await?;
                let dup = format!("dup:{}", of::chave_duplicidade(&o.entrada.link_afiliado));
                if st.get::<String>(&dup).await?.is_some() {
                    return resp(json!({"erro": "oferta com este link já cadastrada"}), 409);
                }
                let seq: u64 = st.get("seq").await?.unwrap_or(0) + 1;
                st.put("seq", seq).await?;
                o.id = format!("of_{seq:06}");
                o.criada_em_ms = agora;
                st.put(&format!("of:{}", o.id), &o).await?;
                st.put(&dup, &o.id).await?;
                Response::from_json(&o)
            }
            (Method::Get, "/listar") => {
                let url = req.url()?;
                let filtro = url
                    .query_pairs()
                    .find(|(k, _)| k == "status")
                    .map(|(_, v)| v.to_string());
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("of:"))
                    .await?;
                let mut lista: Vec<Oferta> = Vec::new();
                for v in mapa.values() {
                    let o: Oferta = serde_wasm_bindgen::from_value(v?)?;
                    let s = serde_json::to_value(o.status)?;
                    if filtro.as_deref().is_none_or(|f| s == f) {
                        lista.push(o);
                    }
                }
                let ultimo: Option<f64> = st.get("ultimo_post_ms").await?;
                resp(json!({"ofertas": lista, "ultimo_post_ms": ultimo}), 200)
            }
            (Method::Post, p) if p.starts_with("/decidir/") => {
                let id = &p["/decidir/".len()..];
                let d: DecidirDo = req.json().await?;
                let chave = format!("of:{id}");
                let Some(mut o) = st.get::<Oferta>(&chave).await? else {
                    return resp(json!({"erro": "oferta não encontrada"}), 404);
                };
                if o.status != StatusOferta::AguardandoRevisao {
                    return resp(
                        json!({"erro": "oferta já decidida", "status": o.status}),
                        409,
                    );
                }
                if d.aprovar {
                    let Some(i) = d.variacao.filter(|i| *i < o.variacoes.len()) else {
                        return resp(json!({"erro": "variação inexistente"}), 400);
                    };
                    o.escolhida = Some(i);
                    o.status = StatusOferta::Aprovada;
                } else {
                    o.status = StatusOferta::Rejeitada;
                }
                o.aprovada_por = Some(d.por);
                st.put(&chave, &o).await?;
                Response::from_json(&o)
            }
            (Method::Get, "/proxima") => {
                let dia = qwm_agents::audit::dia_utc(agora);
                let hoje: u32 = st.get(&format!("dia:{dia}")).await?.unwrap_or(0);
                let ultimo: Option<f64> = st.get("ultimo_post_ms").await?;
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("of:"))
                    .await?;
                let mut prox: Option<Oferta> = None;
                for v in mapa.values() {
                    let o: Oferta = serde_wasm_bindgen::from_value(v?)?;
                    if o.status == StatusOferta::Aprovada
                        && prox
                            .as_ref()
                            .is_none_or(|p| o.criada_em_ms < p.criada_em_ms)
                    {
                        prox = Some(o);
                    }
                }
                resp(
                    json!({"oferta": prox, "ultimo_post_ms": ultimo, "publicadas_hoje": hoje}),
                    200,
                )
            }
            (Method::Post, "/registrar_envio") => {
                let e: EnvioDo = req.json().await?;
                let chave = format!("of:{}", e.id);
                let Some(mut o) = st.get::<Oferta>(&chave).await? else {
                    return resp(json!({"erro": "oferta não encontrada"}), 404);
                };
                o.status = match e.status.as_str() {
                    "publicada" => StatusOferta::Publicada,
                    "simulada" => StatusOferta::Simulada,
                    _ => StatusOferta::Falhou,
                };
                o.publicada_em_ms = Some(agora);
                o.id_post = e.id_post;
                o.erro = e.erro;
                st.put(&chave, &o).await?;
                // falha não conta no intervalo nem no teto
                if o.status != StatusOferta::Falhou {
                    let dia = qwm_agents::audit::dia_utc(agora);
                    let hoje: u32 = st.get(&format!("dia:{dia}")).await?.unwrap_or(0);
                    st.put(&format!("dia:{dia}"), hoje + 1).await?;
                    st.put("ultimo_post_ms", agora).await?;
                }
                Response::from_json(&o)
            }
            _ => resp(json!({"erro": "rota interna desconhecida"}), 404),
        }
    }
}
