//! Worker `quotewarmarket-agentes`.
//!
//! Rotas (todas exigem `Authorization: Bearer <QWM_ADMIN_TOKEN>`):
//! - `POST /api/agentes/{ceo|procurement|licitacoes}` `{ "mensagem": "...", "historico": [...]? }`
//! - `GET  /api/aprovacoes?status=pendente`
//! - `POST /api/aprovacoes/{id}/decisao` `{ "decisao": "aprovado"|"rejeitado", "por": "nome" }`
//!
//! Segredos: `ANTHROPIC_API_KEY`, `QWM_ADMIN_TOKEN`. Sem o token configurado,
//! tudo é recusado (falha fechada).

use qwm_agents::http::{Http, HttpRequest, HttpResponse, Method as HMethod};
use qwm_agents::{AgentConfig, Alcadas, ApprovalSink, Aprovacao, Decisao, Persona, run_agent};
use serde::Deserialize;
use serde_json::{Value, json};
use worker::*;

mod aprovacoes;
pub use aprovacoes::Aprovacoes;

struct FetchHttp;

impl Http for FetchHttp {
    async fn send(&self, r: HttpRequest) -> std::result::Result<HttpResponse, String> {
        let headers = Headers::new();
        for (k, v) in &r.headers {
            headers.set(k, v).map_err(|e| e.to_string())?;
        }
        let mut init = RequestInit::new();
        init.with_method(match r.method {
            HMethod::Get => Method::Get,
            HMethod::Post => Method::Post,
        })
        .with_headers(headers);
        if let Some(b) = r.body {
            init.with_body(Some(b.into()));
        }
        let req = Request::new_with_init(&r.url, &init).map_err(|e| e.to_string())?;
        let mut resp = Fetch::Request(req)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status_code();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        Ok(HttpResponse { status, body })
    }
}

/// Grava pedidos no Durable Object da fila de aprovação.
struct DoSink<'a>(&'a Env);

impl ApprovalSink for DoSink<'_> {
    async fn registrar(&self, pedido: Aprovacao) -> std::result::Result<Aprovacao, String> {
        let body = serde_json::to_string(&pedido).map_err(|e| e.to_string())?;
        let mut resp = do_fetch(self.0, "/registrar", Method::Post, Some(body))
            .await
            .map_err(|e| e.to_string())?;
        if resp.status_code() != 200 {
            return Err(format!(
                "fila de aprovação respondeu {}",
                resp.status_code()
            ));
        }
        resp.json::<Aprovacao>().await.map_err(|e| e.to_string())
    }

    async fn listar(&self, filtro: Option<Decisao>) -> std::result::Result<Vec<Aprovacao>, String> {
        let q = match filtro {
            Some(d) => format!(
                "?status={}",
                serde_json::to_value(d)
                    .map_err(|e| e.to_string())?
                    .as_str()
                    .unwrap_or("")
            ),
            None => String::new(),
        };
        let mut resp = do_fetch(self.0, &format!("/listar{q}"), Method::Get, None)
            .await
            .map_err(|e| e.to_string())?;
        #[derive(Deserialize)]
        struct Lista {
            aprovacoes: Vec<Aprovacao>,
        }
        Ok(resp
            .json::<Lista>()
            .await
            .map_err(|e| e.to_string())?
            .aprovacoes)
    }
}

async fn do_fetch(env: &Env, path: &str, method: Method, body: Option<String>) -> Result<Response> {
    let stub = env
        .durable_object("APROVACOES")?
        .id_from_name("global")?
        .get_stub()?;
    let mut init = RequestInit::new();
    init.with_method(method);
    if let Some(b) = body {
        init.with_body(Some(b.into()));
    }
    let req = Request::new_with_init(&format!("https://aprovacoes{path}"), &init)?;
    stub.fetch_with_request(req).await
}

fn secret(env: &Env, name: &str) -> Option<String> {
    env.secret(name)
        .ok()
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

fn var_i64(env: &Env, name: &str) -> i64 {
    env.var(name)
        .ok()
        .and_then(|v| v.to_string().parse().ok())
        .unwrap_or(0)
}

/// Comparação em tempo constante.
fn mesmo_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn autorizado(req: &Request, env: &Env) -> bool {
    let Some(token) = secret(env, "QWM_ADMIN_TOKEN") else {
        return false;
    };
    let enviado = req
        .headers()
        .get("authorization")
        .ok()
        .flatten()
        .unwrap_or_default();
    enviado
        .strip_prefix("Bearer ")
        .is_some_and(|t| mesmo_token(t, &token))
}

fn erro(status: u16, msg: &str) -> Result<Response> {
    Ok(Response::from_json(&json!({"erro": msg}))?.with_status(status))
}

#[derive(Deserialize)]
struct PedidoAgente {
    mensagem: String,
    #[serde(default)]
    historico: Vec<Value>,
}

async fn agente(mut req: Request, env: &Env, slug: &str) -> Result<Response> {
    let Some(persona) = Persona::from_slug(slug) else {
        return erro(404, "agente desconhecido");
    };
    let Some(api_key) = secret(env, "ANTHROPIC_API_KEY") else {
        return erro(503, "ANTHROPIC_API_KEY não configurada");
    };
    let Ok(p) = req.json::<PedidoAgente>().await else {
        return erro(400, "corpo deve ser {\"mensagem\": \"...\"}");
    };
    if p.mensagem.trim().is_empty() || p.mensagem.len() > 100_000 {
        return erro(400, "mensagem vazia ou grande demais");
    }
    let mut cfg = AgentConfig::new(api_key);
    cfg.alcadas = Alcadas {
        lance_ate: var_i64(env, "QWM_ALCADA_LANCE_CENTAVOS"),
        adjudicacao_ate: var_i64(env, "QWM_ALCADA_ADJUDICACAO_CENTAVOS"),
    };
    let mut messages = p.historico;
    messages.push(json!({"role": "user", "content": p.mensagem}));
    match run_agent(&cfg, persona, messages, &FetchHttp, &DoSink(env)).await {
        Ok(o) => Response::from_json(&json!({
            "agente": persona.nome(),
            "resposta": o.resposta,
            "stop_reason": o.stop_reason,
            "chamadas_de_ferramenta": o.chamadas_de_ferramenta,
            "uso": {"input_tokens": o.input_tokens, "output_tokens": o.output_tokens},
            "historico": o.messages,
        })),
        Err(e) => {
            console_error!("agente {slug}: {e}");
            erro(502, &e.to_string())
        }
    }
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    if !autorizado(&req, &env) {
        return erro(401, "não autorizado");
    }
    let path = req.path();
    let partes: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (req.method(), partes.as_slice()) {
        (Method::Post, ["api", "agentes", slug]) => {
            let slug = slug.to_string();
            agente(req, &env, &slug).await
        }
        (Method::Get, ["api", "aprovacoes"]) => {
            let q = req
                .url()?
                .query()
                .map(|q| format!("?{q}"))
                .unwrap_or_default();
            do_fetch(&env, &format!("/listar{q}"), Method::Get, None).await
        }
        (Method::Post, ["api", "aprovacoes", id, "decisao"]) => {
            let id = id.to_string();
            let mut req = req;
            let body = req.text().await?;
            do_fetch(&env, &format!("/decidir/{id}"), Method::Post, Some(body)).await
        }
        _ => erro(404, "rota não encontrada"),
    }
}
