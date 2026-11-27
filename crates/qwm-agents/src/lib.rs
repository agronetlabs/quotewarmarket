//! Agentes de IA do quotewarmarket.com.
//!
//! Princípios:
//! - **Conta de dinheiro nunca é feita pelo modelo.** Economia, ranking e fee
//!   vêm do `qwm-core` através da ferramenta `avaliar_cotacao`.
//! - **Nenhuma ação externa é executada pelo agente.** Lance, adjudicação,
//!   contrato, submissão em licitação e mensagem a terceiros passam por
//!   `solicitar_aprovacao`, e quem decide é o [`gate`] (código), não o prompt.
//! - **O agente se identifica como IA.** Os nomes (Lucas, Camila) são de
//!   persona; o prompt obriga a dizer que é um assistente de IA.
//! - **Sem dependência de runtime.** A rede entra pelo trait [`http::Http`],
//!   implementado pelo Worker (fetch da Cloudflare) e por mocks nos testes.

pub mod claude;
pub mod gate;
pub mod http;
pub mod personas;
pub mod tools;

pub use claude::{AgentConfig, AgentError, AgentOutcome, run_agent};
pub use gate::{Acao, Alcadas, ApprovalSink, Aprovacao, Decisao};
pub use personas::Persona;
