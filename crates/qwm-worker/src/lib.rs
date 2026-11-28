//! Worker `quotewarmarket-agentes`.
//!
//! Rotas (todas exigem `Authorization: Bearer <QWM_ADMIN_TOKEN>`):
//! - `GET  /painel` (página do dashboard; sem dados, sem token; os dados vêm da API com o token)
//! - `POST /api/agentes/{ceo|procurement|licitacoes|supply_chain|marketing|compliance|financeiro}` `{ "mensagem": "...", "historico": [...]? }`
//! - `GET  /api/metas` · `POST /api/metas/config` · `POST /api/metas/dia` (painel de metas de afiliados)
//! - `GET  /api/aprovacoes?status=pendente`
//! - `POST /api/aprovacoes/{id}/decisao` `{ "decisao": "aprovado"|"rejeitado", "por": "nome" }`
//! - `GET  /api/auditoria?depois=0&limite=100`
//! - `GET  /api/auditoria/verificar`
//! - `GET  /api/custos`
//! - `GET  /api/memoria?consulta=...&diretoria=todas`
//! - `POST /api/memoria` `{ diretoria, tipo, titulo, conteudo, fonte }` (autor: humano)
//! - `GET  /api/oportunidades?dias_min=3&desde=AAAA-MM-DD&limite=100`
//! - `POST /api/oportunidades/varrer` (varredura manual; a automática roda todo dia às 06:00 de Brasília)
//!
//! Segredos: `ANTHROPIC_API_KEY`, `QWM_ADMIN_TOKEN`. Sem o token configurado,
//! tudo é recusado (falha fechada).

use qwm_agents::audit::{Auditor, Evento};
use qwm_agents::http::{Http, HttpRequest, HttpResponse, Method as HMethod};
use qwm_agents::memoria::{self as mem, MemoryStore};
use qwm_agents::{
    AgentConfig, Alcadas, ApprovalSink, Aprovacao, Decisao, Lembranca, Persona, run_agent,
};
use serde::Deserialize;
use serde_json::{Value, json};
use worker::*;

mod aprovacoes;
mod auditoria;
mod memoria;
mod metas;
mod ofertas;
mod oportunidades;
pub use aprovacoes::Aprovacoes;
pub use auditoria::Auditoria;
pub use memoria::Memoria;
pub use metas::Metas;
pub use ofertas::Ofertas;
pub use oportunidades::Oportunidades;

pub(crate) struct FetchHttp;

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

/// Fila de aprovação, memória e auditoria, cada uma no seu Durable Object.
pub(crate) struct DoSink<'a>(pub(crate) &'a Env);

async fn do_json<T: for<'de> Deserialize<'de>>(
    env: &Env,
    binding: &str,
    path: &str,
    method: Method,
    body: Option<String>,
) -> std::result::Result<T, String> {
    let mut resp = do_fetch(env, binding, path, method, body)
        .await
        .map_err(|e| e.to_string())?;
    if resp.status_code() != 200 {
        let t = resp.text().await.unwrap_or_default();
        return Err(format!("{binding} respondeu {}: {t}", resp.status_code()));
    }
    resp.json::<T>().await.map_err(|e| e.to_string())
}

impl ApprovalSink for DoSink<'_> {
    async fn registrar(&self, pedido: Aprovacao) -> std::result::Result<Aprovacao, String> {
        let body = serde_json::to_string(&pedido).map_err(|e| e.to_string())?;
        do_json(self.0, "APROVACOES", "/registrar", Method::Post, Some(body)).await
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
        #[derive(Deserialize)]
        struct Lista {
            aprovacoes: Vec<Aprovacao>,
        }
        let l: Lista = do_json(
            self.0,
            "APROVACOES",
            &format!("/listar{q}"),
            Method::Get,
            None,
        )
        .await?;
        Ok(l.aprovacoes)
    }
}

impl MemoryStore for DoSink<'_> {
    async fn gravar(&self, l: Lembranca) -> std::result::Result<Lembranca, String> {
        let body = serde_json::to_string(&l).map_err(|e| e.to_string())?;
        do_json(self.0, "MEMORIA", "/gravar", Method::Post, Some(body)).await
    }

    async fn carregar(&self, diretorias: &[String]) -> std::result::Result<Vec<Lembranca>, String> {
        #[derive(Deserialize)]
        struct Lista {
            lembrancas: Vec<Lembranca>,
        }
        let body = json!({"diretorias": diretorias}).to_string();
        let l: Lista = do_json(self.0, "MEMORIA", "/carregar", Method::Post, Some(body)).await?;
        Ok(l.lembrancas)
    }
}

impl qwm_agents::oportunidades::OportunidadeStore for DoSink<'_> {
    async fn listar_oportunidades(
        &self,
        dias_min: i64,
        limite: usize,
    ) -> std::result::Result<(Option<String>, Vec<qwm_agents::oportunidades::Oportunidade>), String>
    {
        #[derive(Deserialize)]
        struct Item {
            oportunidade: qwm_agents::oportunidades::Oportunidade,
        }
        #[derive(Deserialize)]
        struct Lista {
            ultima_varredura: Option<String>,
            oportunidades: Vec<Item>,
        }
        let path = format!("/listar?dias_min={dias_min}&limite={limite}");
        let l: Lista = do_json(self.0, "OPORTUNIDADES", &path, Method::Get, None).await?;
        Ok((
            l.ultima_varredura,
            l.oportunidades
                .into_iter()
                .map(|i| i.oportunidade)
                .collect(),
        ))
    }
}

impl Auditor for DoSink<'_> {
    async fn auditar(&self, e: Evento) -> std::result::Result<(), String> {
        let body = serde_json::to_string(&e).map_err(|e| e.to_string())?;
        let _: Value = do_json(self.0, "AUDITORIA", "/registrar", Method::Post, Some(body)).await?;
        Ok(())
    }
}

pub(crate) async fn do_fetch(
    env: &Env,
    binding: &str,
    path: &str,
    method: Method,
    body: Option<String>,
) -> Result<Response> {
    let stub = env
        .durable_object(binding)?
        .id_from_name("global")?
        .get_stub()?;
    let mut init = RequestInit::new();
    init.with_method(method);
    if let Some(b) = body {
        init.with_body(Some(b.into()));
    }
    let req = Request::new_with_init(&format!("https://interno{path}"), &init)?;
    stub.fetch_with_request(req).await
}

pub(crate) fn secret(env: &Env, name: &str) -> Option<String> {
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

pub(crate) fn erro(status: u16, msg: &str) -> Result<Response> {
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
            "custo": {"nano_usd": o.custo_nano_usd, "usd": qwm_agents::audit::usd(o.custo_nano_usd)},
            "historico": o.messages,
        })),
        Err(e) => {
            console_error!("agente {slug}: {e}");
            erro(502, &e.to_string())
        }
    }
}

/// Repassa a resposta de um Durable Object como está.
async fn repassar(env: &Env, binding: &str, path: &str) -> Result<Response> {
    do_fetch(env, binding, path, Method::Get, None).await
}

async fn decidir(mut req: Request, env: &Env, id: &str) -> Result<Response> {
    let body = req.text().await?;
    let mut resp = do_fetch(
        env,
        "APROVACOES",
        &format!("/decidir/{id}"),
        Method::Post,
        Some(body),
    )
    .await?;
    let status = resp.status_code();
    let texto = resp.text().await?;
    if status == 200 {
        let v: Value = serde_json::from_str(&texto).unwrap_or(Value::Null);
        let ev = Evento {
            tipo: "aprovacao".into(),
            agente: "humano".into(),
            detalhes: json!({"id": id, "decisao": v["decisao"], "por": v["decidido_por"], "acao": v["acao"], "valor_centavos": v["valor_centavos"]}),
        };
        if let Err(e) = DoSink(env).auditar(ev).await {
            return erro(
                500,
                &format!("decisão registrada na fila, mas a auditoria falhou: {e}"),
            );
        }
    }
    Ok(Response::ok(texto)?
        .with_status(status)
        .with_headers(Headers::from_iter([("content-type", "application/json")])))
}

async fn memoria_consultar(req: &Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let q = |k: &str| {
        url.query_pairs()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v.to_string())
    };
    let consulta = q("consulta").unwrap_or_default();
    let dir = q("diretoria").unwrap_or_else(|| "todas".into());
    let alvo: Vec<String> = if dir == "todas" {
        mem::DIRETORIAS.iter().map(|s| s.to_string()).collect()
    } else if mem::DIRETORIAS.contains(&dir.as_str()) {
        vec![dir]
    } else {
        return erro(400, "diretoria inválida");
    };
    match DoSink(env).carregar(&alvo).await {
        Ok(todas) => Response::from_json(&json!({"lembrancas": mem::buscar(todas, &consulta, 50)})),
        Err(e) => erro(502, &e),
    }
}

#[derive(Deserialize)]
struct MemoriaHumanaIn {
    diretoria: String,
    tipo: String,
    titulo: String,
    conteudo: String,
    fonte: String,
}

async fn memoria_gravar(mut req: Request, env: &Env) -> Result<Response> {
    let Ok(m) = req.json::<MemoriaHumanaIn>().await else {
        return erro(
            400,
            "corpo deve ter diretoria, tipo, titulo, conteudo e fonte",
        );
    };
    if !mem::TIPOS.contains(&m.tipo.as_str())
        || m.titulo.trim().is_empty()
        || m.conteudo.trim().is_empty()
        || m.fonte.trim().is_empty()
    {
        return erro(400, "tipo inválido ou campo vazio");
    }
    let sink = DoSink(env);
    let l = Lembranca {
        id: String::new(),
        diretoria: m.diretoria,
        tipo: m.tipo,
        titulo: m.titulo,
        conteudo: m.conteudo,
        fonte: m.fonte,
        autor: "humano".into(),
        criado_em_ms: 0.0,
    };
    let gravada = match sink.gravar(l).await {
        Ok(g) => g,
        Err(e) => return erro(400, &e),
    };
    let ev = Evento {
        tipo: "memoria".into(),
        agente: "humano".into(),
        detalhes: json!({"id": gravada.id, "diretoria": gravada.diretoria, "tipo": gravada.tipo, "titulo": gravada.titulo}),
    };
    if let Err(e) = sink.auditar(ev).await {
        return erro(
            500,
            &format!("lembrança gravada, mas a auditoria falhou: {e}"),
        );
    }
    Response::from_json(&gravada)
}

/// Gatilhos em wrangler.toml: `0 9 * * *` varredura do PNCP (sem IA);
/// `0 * * * *` publica (ou simula) a próxima oferta aprovada na Página.
#[event(scheduled)]
async fn agendado(ev: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    if ev.cron() == "0 9 * * *" {
        match oportunidades::varrer(&env).await {
            Ok(r) => console_log!("varredura PNCP: {r}"),
            Err(e) => console_error!("varredura PNCP falhou: {e}"),
        }
    } else if env
        .var("QWM_FB_MODO")
        .ok()
        .map(|v| v.to_string())
        .as_deref()
        != Some("publicar")
    {
        // Em simulação o agendamento não mexe na fila: as ofertas aprovadas
        // ficam esperando o modo real. Simular só pela rota manual.
    } else {
        match ofertas::publicar_proxima(&env).await {
            Ok(r) => console_log!("esteira Facebook: {r}"),
            Err(e) => console_error!("esteira Facebook falhou: {e}"),
        }
    }
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    // API privada: pede aos robôs de busca que não indexem nada.
    if req.method() == Method::Get && req.path() == "/robots.txt" {
        return Response::ok("User-agent: *\nDisallow: /\n");
    }
    // Link de saída rastreado: conta o clique e redireciona ao afiliado.
    if matches!(req.method(), Method::Get | Method::Head)
        && let Some(id) = req.path().strip_prefix("/go/")
    {
        let id = id.trim_end_matches('/').to_string();
        return metas::ir(&req, &env, &id).await;
    }
    // Vitrine pública do site: só ofertas publicadas, sem dados internos.
    if req.path() == "/publico/ofertas" {
        let origem = req.headers().get("origin")?.unwrap_or_default();
        let headers = Headers::new();
        if matches!(
            origem.as_str(),
            "https://quotewarmarket.com" | "https://www.quotewarmarket.com"
        ) {
            headers.set("access-control-allow-origin", &origem)?;
            headers.set("vary", "origin")?;
        }
        if req.method() == Method::Options {
            headers.set("access-control-allow-methods", "GET")?;
            return Ok(Response::empty()?.with_status(204).with_headers(headers));
        }
        if req.method() != Method::Get {
            return erro(405, "só GET");
        }
        let mut r = do_fetch(
            &env,
            "OFERTAS",
            "/listar?status=publicada",
            Method::Get,
            None,
        )
        .await?;
        let v: Value = r.json().await?;
        let lista: Vec<qwm_agents::ofertas::Oferta> =
            serde_json::from_value(v["ofertas"].clone()).unwrap_or_default();
        let itens = qwm_agents::ofertas::vitrine(&lista, Date::now().as_millis() as f64);
        headers.set("cache-control", "public, max-age=300")?;
        headers.set("content-type", "application/json; charset=utf-8")?;
        let corpo = json!({
            "ofertas": itens,
            "aviso": "Links de afiliado: a QuoteWarMarket pode receber comissão pelas compras, sem custo adicional. Preço e estoque são da loja e podem mudar.",
        });
        return Ok(Response::ok(corpo.to_string())?.with_headers(headers));
    }
    // Página do dashboard: só HTML, sem nenhum dado. Os dados vêm da API, que
    // continua exigindo o token. Em produção fica atrás do Cloudflare Access.
    if req.method() == Method::Get && matches!(req.path().as_str(), "/painel" | "/painel/") {
        let headers = Headers::new();
        headers.set("content-type", "text/html; charset=utf-8")?;
        headers.set("cache-control", "no-store")?;
        headers.set("x-frame-options", "DENY")?;
        headers.set("x-content-type-options", "nosniff")?;
        headers.set("referrer-policy", "no-referrer")?;
        headers.set(
            "content-security-policy",
            "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; \
             img-src 'self' data: https://quotewarmarket.com; connect-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        )?;
        return Ok(Response::ok(include_str!("painel.html"))?.with_headers(headers));
    }
    if !autorizado(&req, &env) {
        return erro(401, "não autorizado");
    }
    let path = req.path();
    let query = req
        .url()?
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let partes: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (req.method(), partes.as_slice()) {
        (Method::Post, ["api", "agentes", slug]) => {
            let slug = slug.to_string();
            agente(req, &env, &slug).await
        }
        (Method::Get, ["api", "aprovacoes"]) => {
            repassar(&env, "APROVACOES", &format!("/listar{query}")).await
        }
        (Method::Post, ["api", "aprovacoes", id, "decisao"]) => {
            let id = id.to_string();
            decidir(req, &env, &id).await
        }
        (Method::Get, ["api", "auditoria"]) => {
            repassar(&env, "AUDITORIA", &format!("/listar{query}")).await
        }
        (Method::Get, ["api", "auditoria", "verificar"]) => {
            repassar(&env, "AUDITORIA", "/verificar").await
        }
        (Method::Get, ["api", "custos"]) => repassar(&env, "AUDITORIA", "/custos").await,
        (Method::Get, ["api", "memoria"]) => memoria_consultar(&req, &env).await,
        (Method::Post, ["api", "memoria"]) => memoria_gravar(req, &env).await,
        (Method::Get, ["api", "oportunidades"]) => {
            repassar(&env, "OPORTUNIDADES", &format!("/listar{query}")).await
        }
        (Method::Post, ["api", "oportunidades", "varrer"]) => {
            match oportunidades::varrer(&env).await {
                Ok(r) => Response::from_json(&r),
                Err(e) => erro(502, &e),
            }
        }
        (Method::Get, ["api", "metas"]) => metas::consultar(&env).await,
        (Method::Post, ["api", "metas", "config"]) => metas::definir(req, &env).await,
        (Method::Post, ["api", "metas", "dia"]) => metas::registrar_dia(req, &env).await,
        (Method::Post, ["api", "ofertas"]) => ofertas::criar(req, &env).await,
        (Method::Get, ["api", "ofertas"]) => {
            repassar(&env, "OFERTAS", &format!("/listar{query}")).await
        }
        (Method::Post, ["api", "ofertas", id, acao @ ("aprovar" | "rejeitar")]) => {
            let (id, aprovar) = (id.to_string(), *acao == "aprovar");
            ofertas::decidir(req, &env, &id, aprovar).await
        }
        (Method::Post, ["api", "ofertas", id, "publicada-manual"]) => {
            let id = id.to_string();
            ofertas::marcar_publicada_manual(req, &env, &id).await
        }
        (Method::Post, ["api", "ofertas", "publicar-proxima"]) => {
            match ofertas::publicar_proxima(&env).await {
                Ok(r) => Response::from_json(&r),
                Err(e) => erro(502, &e),
            }
        }
        _ => erro(404, "rota não encontrada"),
    }
}
