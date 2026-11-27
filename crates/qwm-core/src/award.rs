//! Escolha do vencedor: fornecedor único ou compra fragmentada.
//!
//! A compra fragmentada escolhe, item a item, o fornecedor mais barato e
//! depois confere se o frete somado de vários fornecedores não anula o ganho.
//! Ela só é usada quando sai mais barata que o melhor fornecedor único.

use crate::normalize::{NormalizeParams, comparable_cost, full_basket_cost};
use crate::rfq::{Proposal, Rfq};
use crate::{Cents, ItemId, SupplierId};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub supplier: SupplierId,
    pub cost: Cents,
}

/// Propostas válidas que cobrem a cesta inteira, da mais barata à mais cara.
/// Empate: proposta enviada primeiro.
pub fn rank_full_basket(rfq: &Rfq, proposals: &[Proposal], params: NormalizeParams) -> Vec<Ranked> {
    let mut v: Vec<(Ranked, i64)> = proposals
        .iter()
        .filter(|p| rfq.validate(p).is_ok() && rfq.covers_all(p))
        .filter_map(|p| {
            full_basket_cost(rfq, p, params).map(|cost| {
                (
                    Ranked {
                        supplier: p.supplier,
                        cost,
                    },
                    p.submitted_at,
                )
            })
        })
        .collect();
    v.sort_by(|a, b| {
        a.0.cost
            .cmp(&b.0.cost)
            .then(a.1.cmp(&b.1))
            .then(a.0.supplier.cmp(&b.0.supplier))
    });
    v.into_iter().map(|(r, _)| r).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Award {
    Single(Ranked),
    Split {
        by_supplier: BTreeMap<SupplierId, Vec<ItemId>>,
        cost: Cents,
    },
}

impl Award {
    pub fn cost(&self) -> Cents {
        match self {
            Award::Single(r) => r.cost,
            Award::Split { cost, .. } => *cost,
        }
    }
}

/// Melhor adjudicação possível. `None` se nenhum item pode ser comprado.
pub fn best_award(rfq: &Rfq, proposals: &[Proposal], params: NormalizeParams) -> Option<Award> {
    let valid: Vec<&Proposal> = proposals
        .iter()
        .filter(|p| rfq.validate(p).is_ok())
        .collect();

    // Item a item, quem tem o menor custo só de mercadoria.
    let mut by_supplier: BTreeMap<SupplierId, Vec<ItemId>> = BTreeMap::new();
    for item in &rfq.items {
        let best = valid
            .iter()
            .filter_map(|p| {
                let goods = comparable_cost(
                    rfq,
                    &Proposal {
                        freight: 0,
                        ..(*p).clone()
                    },
                    &[item.id],
                    params,
                )?;
                Some((goods, p.submitted_at, p.supplier))
            })
            .min()?;
        by_supplier.entry(best.2).or_default().push(item.id);
    }

    let split_cost: Cents = by_supplier
        .iter()
        .map(|(s, items)| {
            let p = valid
                .iter()
                .find(|p| p.supplier == *s)
                .expect("fornecedor veio de valid");
            comparable_cost(rfq, p, items, params).expect("itens cobertos")
        })
        .sum();

    let single = rank_full_basket(rfq, proposals, params).into_iter().next();
    match single {
        Some(s) if s.cost <= split_cost || by_supplier.len() == 1 => Some(Award::Single(s)),
        _ => Some(Award::Split {
            by_supplier,
            cost: split_cost,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rfq::fixtures::*;

    const P: NormalizeParams = NormalizeParams {
        monthly_rate_bps: 0,
    };

    #[test]
    fn ranking_ignores_partial_and_invalid() {
        let r = rfq();
        let ps = vec![
            simple(1, &[(1, 250), (2, 3_000)]), // 55_000
            simple(2, &[(1, 240), (2, 2_900)]), // 53_000
            simple(3, &[(1, 100)]),             // parcial
            simple(9, &[(1, 100), (2, 100)]),   // não convidado
        ];
        let rank = rank_full_basket(&r, &ps, P);
        assert_eq!(
            rank,
            vec![
                Ranked {
                    supplier: SupplierId(2),
                    cost: 53_000
                },
                Ranked {
                    supplier: SupplierId(1),
                    cost: 55_000
                },
            ]
        );
    }

    #[test]
    fn split_when_cheaper() {
        let r = rfq();
        let ps = vec![
            simple(1, &[(1, 200), (2, 3_500)]), // 20_000 + 35_000 = 55_000
            simple(2, &[(1, 300), (2, 2_000)]), // 30_000 + 20_000 = 50_000
        ];
        // fragmentada: item 1 do 1 (20_000) + item 2 do 2 (20_000) = 40_000
        match best_award(&r, &ps, P).unwrap() {
            Award::Split { by_supplier, cost } => {
                assert_eq!(cost, 40_000);
                assert_eq!(by_supplier[&SupplierId(1)], vec![ItemId(1)]);
                assert_eq!(by_supplier[&SupplierId(2)], vec![ItemId(2)]);
            }
            a => panic!("esperava fragmentada, veio {a:?}"),
        }
    }

    #[test]
    fn freight_can_kill_the_split() {
        let r = rfq();
        let mut a = simple(1, &[(1, 200), (2, 3_500)]);
        let mut b = simple(2, &[(1, 300), (2, 2_000)]);
        a.freight = 15_000; // 70_000 inteiro
        b.freight = 0; // 50_000 inteiro
        // fragmentada: 20_000 + 15_000 + 20_000 = 55_000 > 50_000
        assert_eq!(
            best_award(&r, &[a, b], P),
            Some(Award::Single(Ranked {
                supplier: SupplierId(2),
                cost: 50_000
            }))
        );
    }

    #[test]
    fn nothing_to_buy() {
        let r = rfq();
        assert_eq!(best_award(&r, &[simple(1, &[(1, 200)])], P), None);
    }
}
