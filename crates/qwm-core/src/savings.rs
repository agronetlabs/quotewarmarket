//! Economia verificada e success fee do comprador.
//!
//! economia = custo da 2ª melhor proposta comparável − custo adjudicado.
//! Sem duas propostas comparáveis (cesta inteira), não há economia verificável
//! e, portanto, nada a cobrar. Economia negativa vira zero.

use crate::award::{Award, rank_full_basket};
use crate::normalize::NormalizeParams;
use crate::rfq::{Proposal, Rfq};
use crate::{Bps, Cents, apply_bps};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Savings {
    /// Referência: 2ª melhor proposta da cesta inteira.
    pub reference: Option<Cents>,
    pub awarded: Cents,
    pub verified: Cents,
}

pub fn verified_savings(
    rfq: &Rfq,
    proposals: &[Proposal],
    award: &Award,
    params: NormalizeParams,
) -> Savings {
    let reference = rank_full_basket(rfq, proposals, params)
        .get(1)
        .map(|r| r.cost);
    let awarded = award.cost();
    let verified = reference.map_or(0, |r| (r - awarded).max(0));
    Savings {
        reference,
        awarded,
        verified,
    }
}

/// Fatia do resultado cobrada do comprador.
pub fn success_fee(verified: Cents, fee_bps: Bps) -> Cents {
    apply_bps(verified.max(0), fee_bps)
}

/// Fatura do mês: soma das economias e uma única cobrança sobre o total.
pub fn monthly_invoice(savings: &[Savings], fee_bps: Bps) -> (Cents, Cents) {
    let total: Cents = savings.iter().map(|s| s.verified).sum();
    (total, success_fee(total, fee_bps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::award::best_award;
    use crate::rfq::fixtures::*;

    const P: NormalizeParams = NormalizeParams {
        monthly_rate_bps: 0,
    };

    #[test]
    fn example_from_business_model() {
        // Mesma conta do modelo de negócio (2ª proposta − vencedora, fee 10%).
        let r = rfq();
        let ps = vec![
            simple(1, &[(1, 250), (2, 3_000)]),
            simple(2, &[(1, 240), (2, 2_900)]),
        ];
        let award = best_award(&r, &ps, P).unwrap();
        let s = verified_savings(&r, &ps, &award, P);
        assert_eq!(
            s,
            Savings {
                reference: Some(55_000),
                awarded: 53_000,
                verified: 2_000
            }
        );
        assert_eq!(success_fee(s.verified, 1_000), 200);
    }

    #[test]
    fn single_proposal_has_no_verified_savings() {
        let r = rfq();
        let ps = vec![simple(1, &[(1, 250), (2, 3_000)])];
        let award = best_award(&r, &ps, P).unwrap();
        assert_eq!(verified_savings(&r, &ps, &award, P).verified, 0);
    }

    #[test]
    fn split_savings_measured_against_second_full_basket() {
        let r = rfq();
        let ps = vec![
            simple(1, &[(1, 200), (2, 3_500)]),
            simple(2, &[(1, 300), (2, 2_000)]),
        ];
        let award = best_award(&r, &ps, P).unwrap(); // 40_000 fragmentada
        let s = verified_savings(&r, &ps, &award, P);
        assert_eq!(s.reference, Some(55_000));
        assert_eq!(s.verified, 15_000);
    }

    #[test]
    fn invoice_matches_document_month() {
        // Mês completo do documento: economia 100.000, fee 10% = 10.000
        let s = Savings {
            reference: Some(25_000_000),
            awarded: 15_000_000,
            verified: 10_000_000,
        };
        assert_eq!(monthly_invoice(&[s], 1_000), (10_000_000, 1_000_000));
    }
}
