//! Agentes de IA da QuoteWarMarket.
//!
//! Princípios:
//! - **Conta de dinheiro nunca é feita pelo modelo.** Economia, ranking e fee
//!   vêm do `qwm-core` através da ferramenta `avaliar_cotacao`.
//! - **Nenhuma ação externa é executada pelo agente.** Lance, adjudicação,
//!   contrato, submissão em licitação e mensagem a terceiros passam por
//!   `solicitar_aprovacao`, e quem decide é o [`gate`] (código), não o prompt.
//! - **Tudo fica auditado.** Cada chamada ao modelo e cada ferramenta vira um
//!   registro encadeado por hash ([`audit`]), com custo por agente.
//! - **Memória com permissão.** Cada agente só lê e grava nas diretorias que
//!   o código permite ([`memoria`]).
//! - **O agente se identifica como IA.** Os nomes (Dr. King, Lucas, Camila)
//!   são de persona; o prompt obriga a dizer que é um assistente de IA.
//! - **Sem dependência de runtime.** Rede e armazenamento entram por traits,
//!   implementados pelo Worker e por mocks nos testes.

pub mod audit;
pub mod claude;
pub mod gate;
pub mod http;
pub mod memoria;
pub mod metas;
pub mod ofertas;
pub mod oportunidades;
pub mod personas;
pub mod tools;

pub use audit::{Auditor, Evento};
pub use claude::{AgentConfig, AgentError, AgentOutcome, run_agent};
pub use gate::{Acao, Alcadas, ApprovalSink, Aprovacao, Decisao};
pub use memoria::{Lembranca, MemoryStore};
pub use personas::Persona;

/// Tudo que o agente precisa guardar e ler: fila de aprovação, memória,
/// auditoria e oportunidades da varredura do PNCP.
pub trait Backend: ApprovalSink + MemoryStore + Auditor + oportunidades::OportunidadeStore {}
impl<T: ApprovalSink + MemoryStore + Auditor + oportunidades::OportunidadeStore> Backend for T {}
