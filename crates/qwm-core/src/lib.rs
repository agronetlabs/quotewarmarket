//! Motor de integração entre compradores e fornecedores do quotewarmarket.com.
//!
//! Fluxo coberto:
//! 1. [`matching`]: quais fornecedores podem ser convidados para uma cotação
//!    (categoria, região e convite direto do comprador).
//! 2. [`rfq`]: cotação, propostas e validação de cobertura.
//! 3. [`normalize`]: custo comparável de cada proposta (itens, frete, impostos
//!    e prazo de pagamento trazido a valor presente).
//! 4. [`auction`]: leilão reverso com decremento mínimo.
//! 5. [`award`]: escolha do vencedor ou compra fragmentada entre fornecedores.
//! 6. [`savings`]: economia verificada e success fee.
//!
//! Todo valor em dinheiro é inteiro em centavos ([`Cents`]); percentuais são
//! pontos-base ([`Bps`], 1% = 100). Nada usa ponto flutuante em dinheiro.

pub mod auction;
pub mod award;
pub mod matching;
pub mod normalize;
pub mod rfq;
pub mod savings;

/// Valor em centavos de real.
pub type Cents = i64;
/// Pontos-base: 10_000 = 100%.
pub type Bps = u32;

pub const BPS_DENOM: i128 = 10_000;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u64);
    };
}

id_type!(BuyerId);
id_type!(SupplierId);
id_type!(RfqId);
id_type!(ItemId);

/// Aplica pontos-base a um valor, arredondando para o centavo mais próximo.
pub fn apply_bps(value: Cents, bps: Bps) -> Cents {
    let v = value as i128 * bps as i128;
    let half = BPS_DENOM / 2;
    let r = if v >= 0 {
        (v + half) / BPS_DENOM
    } else {
        (v - half) / BPS_DENOM
    };
    r as Cents
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_bps_rounds_half_up() {
        assert_eq!(apply_bps(10_000, 1_000), 1_000);
        assert_eq!(apply_bps(5, 1_000), 1); // 0,5 centavo -> 1
        assert_eq!(apply_bps(4, 1_000), 0);
    }
}
