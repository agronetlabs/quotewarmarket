//! Portão de aprovação humana.
//!
//! O agente só *pede*; a decisão é deste código. Ações que comprometem a
//! empresa perante terceiros (contrato, submissão em licitação, mensagem
//! externa) sempre esperam um humano. Lance e adjudicação podem ser liberados
//! automaticamente abaixo da alçada configurada.

use qwm_core::Cents;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Acao {
    EnviarLance,
    AdjudicarCompra,
    AssinarContrato,
    SubmeterLicitacao,
    EnviarMensagemExterna,
}

impl Acao {
    pub const TODAS: [&'static str; 5] = [
        "enviar_lance",
        "adjudicar_compra",
        "assinar_contrato",
        "submeter_licitacao",
        "enviar_mensagem_externa",
    ];

    /// Ações que nunca são liberadas automaticamente.
    pub fn sempre_humana(self) -> bool {
        matches!(
            self,
            Acao::AssinarContrato | Acao::SubmeterLicitacao | Acao::EnviarMensagemExterna
        )
    }
}

/// Valores até os quais lance e adjudicação dispensam aprovação.
/// Padrão zero: tudo vai para um humano até a empresa definir as alçadas.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Alcadas {
    pub lance_ate: Cents,
    pub adjudicacao_ate: Cents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decisao {
    LiberadoAutomaticamente,
    Pendente,
    Aprovado,
    Rejeitado,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aprovacao {
    pub id: String,
    pub agente: String,
    pub acao: Acao,
    pub valor_centavos: Cents,
    pub resumo: String,
    pub detalhes: String,
    pub decisao: Decisao,
}

/// Decide sem efeito colateral.
pub fn decidir(acao: Acao, valor: Cents, alcadas: Alcadas) -> Decisao {
    if acao.sempre_humana() || valor < 0 {
        return Decisao::Pendente;
    }
    let limite = match acao {
        Acao::EnviarLance => alcadas.lance_ate,
        Acao::AdjudicarCompra => alcadas.adjudicacao_ate,
        _ => 0,
    };
    if limite > 0 && valor <= limite {
        Decisao::LiberadoAutomaticamente
    } else {
        Decisao::Pendente
    }
}

/// Onde os pedidos ficam registrados (Durable Object no Worker).
#[allow(async_fn_in_trait)]
pub trait ApprovalSink {
    /// Grava o pedido e devolve o registro com o id definitivo.
    async fn registrar(&self, pedido: Aprovacao) -> Result<Aprovacao, String>;
    /// Lista pedidos, opcionalmente só os de uma decisão.
    async fn listar(&self, filtro: Option<Decisao>) -> Result<Vec<Aprovacao>, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Alcadas = Alcadas {
        lance_ate: 100_000,
        adjudicacao_ate: 500_000,
    };

    #[test]
    fn external_commitments_always_need_human() {
        for acao in [
            Acao::AssinarContrato,
            Acao::SubmeterLicitacao,
            Acao::EnviarMensagemExterna,
        ] {
            assert_eq!(decidir(acao, 1, A), Decisao::Pendente);
        }
    }

    #[test]
    fn within_threshold_is_released() {
        assert_eq!(
            decidir(Acao::EnviarLance, 100_000, A),
            Decisao::LiberadoAutomaticamente
        );
        assert_eq!(decidir(Acao::EnviarLance, 100_001, A), Decisao::Pendente);
        assert_eq!(
            decidir(Acao::AdjudicarCompra, 500_000, A),
            Decisao::LiberadoAutomaticamente
        );
    }

    #[test]
    fn default_thresholds_send_everything_to_human() {
        assert_eq!(
            decidir(Acao::EnviarLance, 1, Alcadas::default()),
            Decisao::Pendente
        );
    }

    #[test]
    fn action_names_match_serde() {
        for nome in Acao::TODAS {
            let a: Acao = serde_json::from_value(serde_json::json!(nome)).unwrap();
            assert_eq!(serde_json::to_value(a).unwrap(), nome);
        }
    }
}
