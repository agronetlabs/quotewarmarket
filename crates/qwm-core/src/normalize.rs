//! Custo comparável de uma proposta.
//!
//! custo = (itens pedidos + impostos não inclusos) + frete, trazido a valor
//! presente pelo prazo de pagamento: VP = valor / (1 + taxa_mensal × dias/30).
//! Juros simples, para a regra ser fácil de explicar ao comprador.
//! Só conta a quantidade pedida, mesmo que o fornecedor ofereça mais.

use crate::rfq::{Proposal, Rfq, line_value};
use crate::{BPS_DENOM, Bps, Cents, ItemId, apply_bps};

#[derive(Debug, Clone, Copy)]
pub struct NormalizeParams {
    /// Custo de capital do comprador por mês, em pontos-base (ex.: 150 = 1,5%).
    pub monthly_rate_bps: Bps,
}

/// Valor bruto (itens pedidos + impostos) das linhas indicadas, sem frete.
pub fn goods_cost(rfq: &Rfq, p: &Proposal, items: &[ItemId]) -> Option<Cents> {
    let mut total: Cents = 0;
    for id in items {
        let need = rfq.item(*id)?.quantity;
        let line = p
            .lines
            .iter()
            .find(|l| l.item == *id && l.quantity >= need)?;
        total += line_value(line.unit_price, need);
    }
    Some(total + apply_bps(total, p.tax_bps))
}

/// Traz um valor a pagar em `days` dias para valor presente.
pub fn present_value(value: Cents, days: u32, params: NormalizeParams) -> Cents {
    if days == 0 || params.monthly_rate_bps == 0 {
        return value;
    }
    // denominador em bps×30: 30×10_000 + taxa×dias
    let den = 30 * BPS_DENOM + params.monthly_rate_bps as i128 * days as i128;
    let num = value as i128 * 30 * BPS_DENOM;
    ((num + den / 2) / den) as Cents
}

/// Custo comparável para comprar `items` deste fornecedor (frete inteiro).
/// `None` se a proposta não cobre algum item na quantidade pedida.
pub fn comparable_cost(
    rfq: &Rfq,
    p: &Proposal,
    items: &[ItemId],
    params: NormalizeParams,
) -> Option<Cents> {
    let gross = goods_cost(rfq, p, items)? + p.freight;
    Some(present_value(gross, p.payment_days, params))
}

/// Custo comparável da cesta completa.
pub fn full_basket_cost(rfq: &Rfq, p: &Proposal, params: NormalizeParams) -> Option<Cents> {
    let ids: Vec<ItemId> = rfq.items.iter().map(|i| i.id).collect();
    comparable_cost(rfq, p, &ids, params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rfq::fixtures::*;

    const P: NormalizeParams = NormalizeParams {
        monthly_rate_bps: 200,
    };

    #[test]
    fn freight_and_tax_count() {
        let r = rfq();
        let mut p = simple(1, &[(1, 250), (2, 3_000)]); // 250 + 300 = 550,00
        p.freight = 5_000;
        p.tax_bps = 1_000;
        // (55_000 + 5_500) + 5_000
        assert_eq!(
            full_basket_cost(
                &r,
                &p,
                NormalizeParams {
                    monthly_rate_bps: 0
                }
            ),
            Some(65_500)
        );
    }

    #[test]
    fn payment_term_lowers_cost() {
        // 30 dias a 2% ao mês: 102,00 vira 100,00
        assert_eq!(present_value(10_200, 30, P), 10_000);
        assert_eq!(present_value(10_200, 0, P), 10_200);
    }

    #[test]
    fn partial_proposal_has_no_full_cost() {
        let r = rfq();
        assert_eq!(full_basket_cost(&r, &simple(1, &[(1, 250)]), P), None);
        assert_eq!(
            comparable_cost(&r, &simple(1, &[(1, 250)]), &[ItemId(1)], P),
            Some(25_000)
        );
    }
}
