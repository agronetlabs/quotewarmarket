//! Cotação (RFQ) e propostas.

use crate::{Bps, Cents, ItemId, RfqId, SupplierId};
use std::collections::{BTreeMap, BTreeSet};

/// Quantidades em milésimos da unidade (1 kg = 1_000), para aceitar frações.
pub type Qty = u64;
pub const QTY_DENOM: i128 = 1_000;

#[derive(Debug, Clone)]
pub struct RfqItem {
    pub id: ItemId,
    pub description: String,
    pub unit: String,
    pub quantity: Qty,
}

#[derive(Debug, Clone)]
pub struct Rfq {
    pub id: RfqId,
    pub items: Vec<RfqItem>,
    pub invited: BTreeSet<SupplierId>,
    /// Instante-limite para propostas (segundos Unix).
    pub deadline: i64,
}

#[derive(Debug, Clone)]
pub struct ProposalLine {
    pub item: ItemId,
    /// Preço por unidade inteira, em centavos.
    pub unit_price: Cents,
    pub quantity: Qty,
}

#[derive(Debug, Clone)]
pub struct Proposal {
    pub supplier: SupplierId,
    pub rfq: RfqId,
    pub lines: Vec<ProposalLine>,
    pub freight: Cents,
    /// Impostos não inclusos no preço, sobre o valor dos itens.
    pub tax_bps: Bps,
    pub payment_days: u32,
    pub submitted_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    NotInvited,
    WrongRfq,
    Late,
    UnknownItem(ItemId),
    DuplicateItem(ItemId),
    NonPositivePrice(ItemId),
    NegativeFreight,
}

/// Valor de uma linha em centavos: preço unitário × quantidade, arredondado.
pub fn line_value(unit_price: Cents, qty: Qty) -> Cents {
    let v = unit_price as i128 * qty as i128;
    ((v + QTY_DENOM / 2) / QTY_DENOM) as Cents
}

impl Rfq {
    pub fn item(&self, id: ItemId) -> Option<&RfqItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Valida a proposta contra a cotação. Não exige cobrir todos os itens:
    /// propostas parciais servem para a compra fragmentada.
    pub fn validate(&self, p: &Proposal) -> Result<(), Invalid> {
        if p.rfq != self.id {
            return Err(Invalid::WrongRfq);
        }
        if !self.invited.contains(&p.supplier) {
            return Err(Invalid::NotInvited);
        }
        if p.submitted_at > self.deadline {
            return Err(Invalid::Late);
        }
        if p.freight < 0 {
            return Err(Invalid::NegativeFreight);
        }
        let mut seen = BTreeSet::new();
        for l in &p.lines {
            if self.item(l.item).is_none() {
                return Err(Invalid::UnknownItem(l.item));
            }
            if !seen.insert(l.item) {
                return Err(Invalid::DuplicateItem(l.item));
            }
            if l.unit_price <= 0 {
                return Err(Invalid::NonPositivePrice(l.item));
            }
        }
        Ok(())
    }

    /// A proposta atende todos os itens na quantidade pedida?
    pub fn covers_all(&self, p: &Proposal) -> bool {
        let offered: BTreeMap<ItemId, Qty> = p.lines.iter().map(|l| (l.item, l.quantity)).collect();
        self.items
            .iter()
            .all(|i| offered.get(&i.id).is_some_and(|q| *q >= i.quantity))
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub fn rfq() -> Rfq {
        Rfq {
            id: RfqId(1),
            items: vec![
                RfqItem {
                    id: ItemId(1),
                    description: "Cabo 2,5mm".into(),
                    unit: "m".into(),
                    quantity: 100_000,
                },
                RfqItem {
                    id: ItemId(2),
                    description: "Disjuntor 20A".into(),
                    unit: "un".into(),
                    quantity: 10_000,
                },
            ],
            invited: [SupplierId(1), SupplierId(2), SupplierId(3)].into(),
            deadline: 1_000,
        }
    }

    /// Proposta à vista, sem frete nem imposto extra.
    pub fn simple(supplier: u64, prices: &[(u64, Cents)]) -> Proposal {
        let r = rfq();
        Proposal {
            supplier: SupplierId(supplier),
            rfq: RfqId(1),
            lines: prices
                .iter()
                .map(|(item, price)| ProposalLine {
                    item: ItemId(*item),
                    unit_price: *price,
                    quantity: r.item(ItemId(*item)).map_or(1_000, |i| i.quantity),
                })
                .collect(),
            freight: 0,
            tax_bps: 0,
            payment_days: 0,
            submitted_at: 10,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    #[test]
    fn line_value_uses_thousandths() {
        assert_eq!(line_value(250, 100_000), 25_000); // 100 m × R$ 2,50
        assert_eq!(line_value(999, 1_500), 1_499); // 1,5 × 9,99 = 14,985 -> 14,99
    }

    #[test]
    fn validation_rules() {
        let r = rfq();
        assert_eq!(r.validate(&simple(1, &[(1, 250)])), Ok(()));
        assert_eq!(
            r.validate(&simple(9, &[(1, 250)])),
            Err(Invalid::NotInvited)
        );
        let mut late = simple(1, &[(1, 250)]);
        late.submitted_at = 2_000;
        assert_eq!(r.validate(&late), Err(Invalid::Late));
        assert_eq!(
            r.validate(&simple(1, &[(7, 250)])),
            Err(Invalid::UnknownItem(ItemId(7)))
        );
        assert_eq!(
            r.validate(&simple(1, &[(1, 250), (1, 240)])),
            Err(Invalid::DuplicateItem(ItemId(1)))
        );
        assert_eq!(
            r.validate(&simple(1, &[(1, 0)])),
            Err(Invalid::NonPositivePrice(ItemId(1)))
        );
    }

    #[test]
    fn coverage() {
        let r = rfq();
        assert!(r.covers_all(&simple(1, &[(1, 250), (2, 3_000)])));
        assert!(!r.covers_all(&simple(1, &[(1, 250)])));
        let mut short = simple(1, &[(1, 250), (2, 3_000)]);
        short.lines[1].quantity = 5_000;
        assert!(!r.covers_all(&short));
    }
}
