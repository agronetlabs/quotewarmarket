//! Loop do agente sobre a API de Mensagens da Claude (HTTP direto: não há SDK
//! oficial para Rust).
//!
//! - Modelo `claude-opus-5-5`, effort explícito (o padrão do modelo é medium).
//! - Fallback do servidor ligado (`fallbacks: "default"`) para recusas.
//! - O conteúdo do assistente volta inteiro e sem edição a cada volta
//!   (blocos de thinking e de fallback incluídos).
//! - Todos os resultados de ferramenta de uma volta vão numa única mensagem.

use crate::Backend;
use crate::audit::{Evento, custo_nano_usd};
use crate::gate::Alcadas;
use crate::http::{Http, HttpRequest, Method};
use crate::personas::Persona;
use crate::tools::{PNCP_BASE, ToolCtx, executar};
use serde_json::{Value, json};

pub const API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const API_VERSION: &str = "2026-10-21";
pub const MODEL: &str = "claude-opus-5-5";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub api_key: String,
    pub api_url: String,
    pub model: String,
    pub effort: String,
    pub max_tokens: u32,
    /// Limite de voltas modelo → ferramenta → modelo.
    pub max_turns: usize,
    pub alcadas: Alcadas,
    pub pncp_base: String,
}

impl AgentConfig {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            api_url: API_URL.into(),
            model: MODEL.into(),
            effort: "high".into(),
            max_tokens: 16_000,
            max_turns: 12,
            alcadas: Alcadas::default(),
            pncp_base: PNCP_BASE.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgentError {
    Http(String),
    Api {
        status: u16,
        body: String,
    },
    BadResponse(String),
    TooManyTurns(usize),
    /// A trilha de auditoria não gravou: o agente para em vez de seguir sem registro.
    Auditoria(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::Http(e) => write!(f, "falha de rede: {e}"),
            AgentError::Api { status, body } => write!(f, "API respondeu {status}: {body}"),
            AgentError::BadResponse(e) => write!(f, "resposta inesperada da API: {e}"),
            AgentError::TooManyTurns(n) => write!(f, "o agente passou de {n} voltas sem concluir"),
            AgentError::Auditoria(e) => {
                write!(f, "auditoria indisponível, operação interrompida: {e}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentOutcome {
    /// Texto final para o usuário.
    pub resposta: String,
    /// `end_turn`, `refusal` ou `max_tokens`.
    pub stop_reason: String,
    /// Conversa completa, para continuar depois.
    pub messages: Vec<Value>,
    pub chamadas_de_ferramenta: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Custo total em nanodólares, incluindo especialistas acionados.
    pub custo_nano_usd: u64,
}

fn body(cfg: &AgentConfig, persona: Persona, messages: &[Value]) -> Value {
    json!({
        "model": cfg.model,
        "max_tokens": cfg.max_tokens,
        "system": [{"type": "text", "text": persona.system_prompt(), "cache_control": {"type": "ephemeral"}}],
        "tools": persona.tools(),
        "output_config": {"effort": cfg.effort},
        "fallbacks": "default",
        "messages": messages,
    })
}

fn texto(content: &[Value]) -> String {
    content
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// O CEO aciona um especialista numa conversa nova. Especialistas não delegam,
/// então a recursão tem profundidade 1.
async fn delegar<H: Http, S: Backend>(
    cfg: &AgentConfig,
    input: &Value,
    http: &H,
    sink: &S,
) -> Result<(Value, u64, u64, u64), String> {
    let agente = input["agente"].as_str().unwrap_or("");
    let pedido = input["pedido"].as_str().unwrap_or("").trim();
    let sub = Persona::from_slug(agente)
        .filter(|p| *p != Persona::Ceo)
        .ok_or_else(|| format!("agente inválido: {agente}"))?;
    if pedido.is_empty() {
        return Err("pedido vazio".into());
    }
    let msgs = vec![json!({"role": "user", "content": pedido})];
    let o = Box::pin(run_agent(cfg, sub, msgs, http, sink))
        .await
        .map_err(|e| format!("{} não respondeu: {e}", sub.nome()))?;
    Ok((
        json!({"agente": sub.nome(), "resposta": o.resposta, "stop_reason": o.stop_reason}),
        o.input_tokens,
        o.output_tokens,
        o.custo_nano_usd,
    ))
}

fn resumo(v: &Value, max: usize) -> String {
    let s = v.to_string();
    if s.len() <= max {
        return s;
    }
    let mut corte = max;
    while !s.is_char_boundary(corte) {
        corte -= 1;
    }
    format!("{}…", &s[..corte])
}

/// Roda o agente a partir de uma conversa (a última mensagem deve ser do usuário).
pub async fn run_agent<H: Http, S: Backend>(
    cfg: &AgentConfig,
    persona: Persona,
    mut messages: Vec<Value>,
    http: &H,
    sink: &S,
) -> Result<AgentOutcome, AgentError> {
    let ctx = ToolCtx {
        http,
        sink,
        alcadas: cfg.alcadas,
        agente: persona.slug(),
        persona,
        pncp_base: &cfg.pncp_base,
    };
    let (mut calls, mut tin, mut tout, mut custo) = (0, 0u64, 0u64, 0u64);
    let auditar = |e: Evento| async move { sink.auditar(e).await.map_err(AgentError::Auditoria) };

    for _ in 0..cfg.max_turns {
        let req = HttpRequest {
            method: Method::Post,
            url: cfg.api_url.clone(),
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-api-key".into(), cfg.api_key.clone()),
                ("anthropic-version".into(), API_VERSION.into()),
                ("anthropic-beta".into(), FALLBACK_BETA.into()),
            ],
            body: Some(body(cfg, persona, &messages).to_string()),
        };
        let resp = http.send(req).await.map_err(AgentError::Http)?;
        if resp.status != 200 {
            auditar(Evento {
                tipo: "chamada_modelo".into(),
                agente: persona.slug().into(),
                detalhes: json!({"modelo": cfg.model, "erro_http": resp.status}),
            })
            .await?;
            return Err(AgentError::Api {
                status: resp.status,
                body: resp.body,
            });
        }
        let msg: Value =
            serde_json::from_str(&resp.body).map_err(|e| AgentError::BadResponse(e.to_string()))?;
        tin += msg["usage"]["input_tokens"].as_u64().unwrap_or(0)
            + msg["usage"]["cache_read_input_tokens"]
                .as_u64()
                .unwrap_or(0)
            + msg["usage"]["cache_creation_input_tokens"]
                .as_u64()
                .unwrap_or(0);
        tout += msg["usage"]["output_tokens"].as_u64().unwrap_or(0);
        let content = msg["content"]
            .as_array()
            .cloned()
            .ok_or_else(|| AgentError::BadResponse("sem content".into()))?;
        let stop = msg["stop_reason"].as_str().unwrap_or("").to_string();
        let modelo_servido = msg["model"].as_str().unwrap_or(&cfg.model).to_string();
        let custo_chamada = custo_nano_usd(&modelo_servido, &msg["usage"]);
        custo += custo_chamada.unwrap_or(0);
        auditar(Evento {
            tipo: "chamada_modelo".into(),
            agente: persona.slug().into(),
            detalhes: json!({
                "modelo": modelo_servido,
                "stop_reason": stop,
                "uso": msg["usage"],
                "custo_nano_usd": custo_chamada,
                "id_mensagem": msg["id"],
            }),
        })
        .await?;
        messages.push(json!({"role": "assistant", "content": content}));

        if stop != "tool_use" {
            let resposta = match stop.as_str() {
                "refusal" => {
                    "O modelo recusou este pedido. Reformule ou fale com a equipe.".to_string()
                }
                _ => texto(&content),
            };
            return Ok(AgentOutcome {
                resposta,
                stop_reason: stop,
                messages,
                chamadas_de_ferramenta: calls,
                input_tokens: tin,
                output_tokens: tout,
                custo_nano_usd: custo,
            });
        }

        let mut results = Vec::new();
        for b in content.iter().filter(|b| b["type"] == "tool_use") {
            calls += 1;
            let id = b["id"].clone();
            let nome = b["name"].as_str().unwrap_or("");
            let saida = if nome == "consultar_agente" && persona == Persona::Ceo {
                match delegar(cfg, &b["input"], http, sink).await {
                    Ok((v, i, o, c)) => {
                        tin += i;
                        tout += o;
                        custo += c;
                        Ok(v)
                    }
                    Err(e) => Err(e),
                }
            } else {
                executar(nome, &b["input"], &ctx).await
            };
            auditar(Evento {
                tipo: "ferramenta".into(),
                agente: persona.slug().into(),
                detalhes: json!({
                    "nome": nome,
                    "ok": saida.is_ok(),
                    "entrada": resumo(&b["input"], 2_000),
                    "erro": saida.as_ref().err(),
                }),
            })
            .await?;
            let r = match saida {
                Ok(v) => {
                    json!({"type": "tool_result", "tool_use_id": id, "content": v.to_string()})
                }
                Err(e) => {
                    json!({"type": "tool_result", "tool_use_id": id, "content": e, "is_error": true})
                }
            };
            results.push(r);
        }
        if results.is_empty() {
            return Err(AgentError::BadResponse(
                "stop_reason tool_use sem bloco tool_use".into(),
            ));
        }
        messages.push(json!({"role": "user", "content": results}));
    }
    Err(AgentError::TooManyTurns(cfg.max_turns))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpResponse, block_on};
    use crate::tools::tests::MemSink;
    use std::cell::RefCell;

    /// Devolve respostas prontas, na ordem, e guarda os pedidos.
    struct Script {
        respostas: RefCell<Vec<(u16, Value)>>,
        pedidos: RefCell<Vec<HttpRequest>>,
    }
    impl Script {
        fn new(r: Vec<(u16, Value)>) -> Self {
            Self {
                respostas: RefCell::new(r.into_iter().rev().collect()),
                pedidos: RefCell::default(),
            }
        }
    }
    impl Http for Script {
        async fn send(&self, r: HttpRequest) -> Result<HttpResponse, String> {
            self.pedidos.borrow_mut().push(r);
            let (status, v) = self
                .respostas
                .borrow_mut()
                .pop()
                .ok_or("acabou o roteiro")?;
            Ok(HttpResponse {
                status,
                body: v.to_string(),
            })
        }
    }

    fn user(t: &str) -> Vec<Value> {
        vec![json!({"role": "user", "content": t})]
    }

    #[test]
    fn tool_loop_runs_tool_and_returns_text() {
        let http = Script::new(vec![
            (
                200,
                json!({
                    "stop_reason": "tool_use",
                    "content": [
                        {"type": "thinking", "thinking": "", "signature": "sig"},
                        {"type": "tool_use", "id": "t1", "name": "solicitar_aprovacao",
                         "input": {"acao": "adjudicar_compra", "valor_centavos": 53000, "resumo": "r", "detalhes": "d"}}
                    ],
                    "usage": {"input_tokens": 10, "output_tokens": 5}
                }),
            ),
            (
                200,
                json!({
                    "stop_reason": "end_turn",
                    "content": [{"type": "text", "text": "Pedido apr_1 pendente."}],
                    "usage": {"input_tokens": 20, "output_tokens": 7}
                }),
            ),
        ]);
        let sink = MemSink::default();
        let cfg = AgentConfig::new("k");
        let out = block_on(run_agent(
            &cfg,
            Persona::Procurement,
            user("fechar"),
            &http,
            &sink,
        ))
        .unwrap();
        assert_eq!(out.resposta, "Pedido apr_1 pendente.");
        assert_eq!(out.chamadas_de_ferramenta, 1);
        assert_eq!((out.input_tokens, out.output_tokens), (30, 12));
        assert_eq!(sink.0.borrow().len(), 1);

        // auditoria: chamada, ferramenta, chamada; custo pela tabela do Opus 5.5
        let ev = sink.2.borrow();
        let tipos: Vec<&str> = ev.iter().map(|e| e.tipo.as_str()).collect();
        assert_eq!(
            tipos,
            vec!["chamada_modelo", "ferramenta", "chamada_modelo"]
        );
        assert_eq!(ev[1].detalhes["nome"], "solicitar_aprovacao");
        assert_eq!(ev[1].detalhes["ok"], true);
        assert!(ev.iter().all(|e| e.agente == "procurement"));
        assert_eq!(
            out.custo_nano_usd,
            (10 * 4_000 + 5 * 20_000) + (20 * 4_000 + 7 * 20_000)
        );

        // segundo pedido leva o assistente inteiro (thinking incluso) e o tool_result
        let p = http.pedidos.borrow();
        let b: Value = serde_json::from_str(p[1].body.as_ref().unwrap()).unwrap();
        let msgs = b["messages"].as_array().unwrap();
        assert_eq!(msgs[1]["content"][0]["type"], "thinking");
        assert_eq!(msgs[2]["content"][0]["tool_use_id"], "t1");
        assert_eq!(b["model"], MODEL);
        assert_eq!(b["output_config"]["effort"], "high");
        assert_eq!(b["fallbacks"], "default");
        assert!(b.get("thinking").is_none());
        assert!(
            p[0].headers
                .contains(&("anthropic-version".into(), API_VERSION.into()))
        );
    }

    #[test]
    fn tool_errors_go_back_as_is_error() {
        let http = Script::new(vec![
            (
                200,
                json!({"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "t1", "name": "nao_existe", "input": {}}]}),
            ),
            (
                200,
                json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}]}),
            ),
        ]);
        let sink = MemSink::default();
        block_on(run_agent(
            &AgentConfig::new("k"),
            Persona::Licitacoes,
            user("x"),
            &http,
            &sink,
        ))
        .unwrap();
        let p = http.pedidos.borrow();
        let b: Value = serde_json::from_str(p[1].body.as_ref().unwrap()).unwrap();
        assert_eq!(b["messages"][2]["content"][0]["is_error"], true);
    }

    #[test]
    fn refusal_and_api_errors() {
        let sink = MemSink::default();
        let http = Script::new(vec![(
            200,
            json!({"stop_reason": "refusal", "content": []}),
        )]);
        let out = block_on(run_agent(
            &AgentConfig::new("k"),
            Persona::Procurement,
            user("x"),
            &http,
            &sink,
        ))
        .unwrap();
        assert_eq!(out.stop_reason, "refusal");

        let http = Script::new(vec![(429, json!({"error": "rate"}))]);
        let e = block_on(run_agent(
            &AgentConfig::new("k"),
            Persona::Procurement,
            user("x"),
            &http,
            &sink,
        ))
        .unwrap_err();
        assert!(matches!(e, AgentError::Api { status: 429, .. }));
    }

    #[test]
    fn ceo_delegates_to_specialist() {
        let http = Script::new(vec![
            // CEO pede ao Lucas
            (
                200,
                json!({"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "c1", "name": "consultar_agente",
                "input": {"agente": "procurement", "pedido": "avalie a cotação X"}}], "usage": {"input_tokens": 1, "output_tokens": 1}}),
            ),
            // Lucas responde direto
            (
                200,
                json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "economia R$ 20,00"}], "usage": {"input_tokens": 2, "output_tokens": 2}}),
            ),
            // CEO fecha
            (
                200,
                json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "DR. KING: ok"}], "usage": {"input_tokens": 4, "output_tokens": 4}}),
            ),
        ]);
        let sink = MemSink::default();
        let out = block_on(run_agent(
            &AgentConfig::new("k"),
            Persona::Ceo,
            user("painel"),
            &http,
            &sink,
        ))
        .unwrap();
        assert_eq!(out.resposta, "DR. KING: ok");
        assert_eq!((out.input_tokens, out.output_tokens), (7, 7));
        let p = http.pedidos.borrow();
        let sub: Value = serde_json::from_str(p[1].body.as_ref().unwrap()).unwrap();
        assert!(
            sub["system"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Lucas Mendes")
        );
        assert_eq!(sub["messages"][0]["content"], "avalie a cotação X");
        let ceo: Value = serde_json::from_str(p[2].body.as_ref().unwrap()).unwrap();
        assert!(
            ceo["messages"][2]["content"][0]["content"]
                .as_str()
                .unwrap()
                .contains("economia R$ 20,00")
        );
    }

    #[test]
    fn specialist_cannot_delegate_and_ceo_cannot_call_itself() {
        let sink = MemSink::default();
        let http = Script::new(vec![
            (
                200,
                json!({"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "c1", "name": "consultar_agente", "input": {"agente": "ceo", "pedido": "x"}}]}),
            ),
            (
                200,
                json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}]}),
            ),
        ]);
        block_on(run_agent(
            &AgentConfig::new("k"),
            Persona::Ceo,
            user("x"),
            &http,
            &sink,
        ))
        .unwrap();
        let b: Value =
            serde_json::from_str(http.pedidos.borrow()[1].body.as_ref().unwrap()).unwrap();
        assert_eq!(b["messages"][2]["content"][0]["is_error"], true);

        let http = Script::new(vec![
            (
                200,
                json!({"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "c1", "name": "consultar_agente", "input": {"agente": "licitacoes", "pedido": "x"}}]}),
            ),
            (
                200,
                json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}]}),
            ),
        ]);
        block_on(run_agent(
            &AgentConfig::new("k"),
            Persona::Procurement,
            user("x"),
            &http,
            &sink,
        ))
        .unwrap();
        assert_eq!(http.pedidos.borrow().len(), 2); // não abriu sub-agente
    }

    /// Se a auditoria falhar, o agente para em vez de seguir sem registro.
    #[test]
    fn audit_failure_stops_the_agent() {
        struct SemAuditoria(MemSink);
        impl crate::gate::ApprovalSink for SemAuditoria {
            async fn registrar(&self, p: crate::Aprovacao) -> Result<crate::Aprovacao, String> {
                self.0.registrar(p).await
            }
            async fn listar(
                &self,
                f: Option<crate::Decisao>,
            ) -> Result<Vec<crate::Aprovacao>, String> {
                self.0.listar(f).await
            }
        }
        impl crate::memoria::MemoryStore for SemAuditoria {
            async fn gravar(&self, l: crate::Lembranca) -> Result<crate::Lembranca, String> {
                self.0.gravar(l).await
            }
            async fn carregar(&self, d: &[String]) -> Result<Vec<crate::Lembranca>, String> {
                self.0.carregar(d).await
            }
        }
        impl crate::oportunidades::OportunidadeStore for SemAuditoria {
            async fn listar_oportunidades(
                &self,
                d: i64,
                l: usize,
            ) -> Result<(Option<String>, Vec<crate::oportunidades::Oportunidade>), String>
            {
                self.0.listar_oportunidades(d, l).await
            }
        }
        impl crate::audit::Auditor for SemAuditoria {
            async fn auditar(&self, _: Evento) -> Result<(), String> {
                Err("fora do ar".into())
            }
        }
        let http = Script::new(vec![(
            200,
            json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}]}),
        )]);
        let e = block_on(run_agent(
            &AgentConfig::new("k"),
            Persona::Procurement,
            user("x"),
            &http,
            &SemAuditoria(MemSink::default()),
        ))
        .unwrap_err();
        assert!(matches!(e, AgentError::Auditoria(_)));
    }

    #[test]
    fn turn_limit() {
        let tool = json!({"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "t", "name": "x", "input": {}}]});
        let http = Script::new(vec![(200, tool.clone()), (200, tool)]);
        let mut cfg = AgentConfig::new("k");
        cfg.max_turns = 2;
        let e = block_on(run_agent(
            &cfg,
            Persona::Procurement,
            user("x"),
            &http,
            &MemSink::default(),
        ))
        .unwrap_err();
        assert_eq!(e, AgentError::TooManyTurns(2));
    }
}
