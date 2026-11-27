//! Leilão reverso sobre o custo comparável da cesta.
//!
//! Regras:
//! - só fornecedores convidados lançam;
//! - todo lance precisa ser menor que o último lance do próprio fornecedor;
//! - para assumir a liderança, o lance precisa ficar abaixo do melhor lance
//!   atual pelo decremento mínimo; lances que melhoram a própria posição sem
//!   passar o líder são aceitos (o fornecedor sobe no ranking);
//! - empate é decidido por quem lançou primeiro;
//! - lance depois do encerramento é recusado.

use crate::{Bps, Cents, SupplierId, apply_bps};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BidError {
    NotInvited,
    Closed,
    NonPositive,
    NotBelowOwnLast { last: Cents },
    TiesOrBeatsLeaderWithoutDecrement { max_allowed: Cents },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bid {
    pub supplier: SupplierId,
    pub amount: Cents,
    pub at: i64,
    seq: u64,
}

#[derive(Debug, Clone)]
pub struct ReverseAuction {
    invited: BTreeSet<SupplierId>,
    ends_at: i64,
    min_decrement_bps: Bps,
    last: BTreeMap<SupplierId, Bid>,
    history: Vec<Bid>,
}

impl ReverseAuction {
    pub fn new(invited: BTreeSet<SupplierId>, ends_at: i64, min_decrement_bps: Bps) -> Self {
        Self {
            invited,
            ends_at,
            min_decrement_bps,
            last: BTreeMap::new(),
            history: Vec::new(),
        }
    }

    pub fn leader(&self) -> Option<Bid> {
        self.ranking().first().copied()
    }

    /// Melhor lance de cada fornecedor, do menor para o maior.
    pub fn ranking(&self) -> Vec<Bid> {
        let mut v: Vec<Bid> = self.last.values().copied().collect();
        v.sort_by(|a, b| a.amount.cmp(&b.amount).then(a.seq.cmp(&b.seq)));
        v
    }

    /// Posição do fornecedor (1 = líder).
    pub fn position(&self, s: SupplierId) -> Option<usize> {
        self.ranking()
            .iter()
            .position(|b| b.supplier == s)
            .map(|i| i + 1)
    }

    pub fn history(&self) -> &[Bid] {
        &self.history
    }

    pub fn place(
        &mut self,
        supplier: SupplierId,
        amount: Cents,
        at: i64,
    ) -> Result<usize, BidError> {
        if !self.invited.contains(&supplier) {
            return Err(BidError::NotInvited);
        }
        if at > self.ends_at {
            return Err(BidError::Closed);
        }
        if amount <= 0 {
            return Err(BidError::NonPositive);
        }
        if let Some(own) = self.last.get(&supplier)
            && amount >= own.amount
        {
            return Err(BidError::NotBelowOwnLast { last: own.amount });
        }
        if let Some(leader) = self.leader()
            && leader.supplier != supplier
            && amount <= leader.amount
        {
            let max_allowed =
                leader.amount - apply_bps(leader.amount, self.min_decrement_bps).max(1);
            if amount > max_allowed {
                return Err(BidError::TiesOrBeatsLeaderWithoutDecrement { max_allowed });
            }
        }
        let bid = Bid {
            supplier,
            amount,
            at,
            seq: self.history.len() as u64,
        };
        self.history.push(bid);
        self.last.insert(supplier, bid);
        Ok(self.position(supplier).expect("acabou de lançar"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auction() -> ReverseAuction {
        ReverseAuction::new(
            [SupplierId(1), SupplierId(2), SupplierId(3)].into(),
            100,
            100,
        ) // 1%
    }

    #[test]
    fn leader_needs_minimum_decrement() {
        let mut a = auction();
        assert_eq!(a.place(SupplierId(1), 100_000, 1), Ok(1));
        // 99_500 fica a menos de 1% do líder
        assert_eq!(
            a.place(SupplierId(2), 99_500, 2),
            Err(BidError::TiesOrBeatsLeaderWithoutDecrement {
                max_allowed: 99_000
            })
        );
        assert_eq!(a.place(SupplierId(2), 99_000, 3), Ok(1));
        assert_eq!(a.position(SupplierId(1)), Some(2));
    }

    #[test]
    fn improving_own_position_without_beating_leader() {
        let mut a = auction();
        a.place(SupplierId(1), 90_000, 1).unwrap();
        a.place(SupplierId(2), 120_000, 2).unwrap();
        a.place(SupplierId(3), 110_000, 3).unwrap();
        assert_eq!(a.place(SupplierId(2), 100_000, 4), Ok(2));
        assert_eq!(
            a.place(SupplierId(2), 100_000, 5),
            Err(BidError::NotBelowOwnLast { last: 100_000 })
        );
    }

    #[test]
    fn closed_and_not_invited() {
        let mut a = auction();
        assert_eq!(a.place(SupplierId(9), 1, 1), Err(BidError::NotInvited));
        assert_eq!(a.place(SupplierId(1), 1, 101), Err(BidError::Closed));
        assert_eq!(a.place(SupplierId(1), 0, 1), Err(BidError::NonPositive));
    }

    #[test]
    fn tie_goes_to_first_bid() {
        let mut a = ReverseAuction::new([SupplierId(1), SupplierId(2)].into(), 100, 0);
        a.place(SupplierId(1), 120_000, 1).unwrap();
        a.place(SupplierId(2), 130_000, 2).unwrap();
        // decremento 0 ainda exige 1 centavo para passar o líder
        assert!(a.place(SupplierId(2), 120_000, 3).is_err());
        assert_eq!(a.leader().unwrap().supplier, SupplierId(1));
    }
}
