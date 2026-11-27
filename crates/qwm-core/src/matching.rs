//! Quem pode receber uma cotação.
//!
//! Regra de rede: o comprador convida os fornecedores com quem já trabalha
//! (convite direto, sempre aceito se a categoria bate). Fornecedores Premium
//! também podem ser descobertos por categoria dentro do raio do comprador.

use crate::SupplierId;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoPoint {
    pub lat: f64,
    pub lon: f64,
}

impl GeoPoint {
    /// Distância em km pela fórmula de haversine.
    pub fn distance_km(self, other: GeoPoint) -> f64 {
        const R: f64 = 6_371.0;
        let (la1, la2) = (self.lat.to_radians(), other.lat.to_radians());
        let dla = (other.lat - self.lat).to_radians();
        let dlo = (other.lon - self.lon).to_radians();
        let a = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
        2.0 * R * a.sqrt().asin()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Basic,
    Premium,
}

#[derive(Debug, Clone)]
pub struct Supplier {
    pub id: SupplierId,
    pub categories: BTreeSet<String>,
    pub location: GeoPoint,
    /// Raio em km que o fornecedor atende.
    pub service_radius_km: f64,
    pub plan: Plan,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct MatchRequest<'a> {
    pub category: &'a str,
    pub buyer_location: GeoPoint,
    /// Fornecedores convidados diretamente pelo comprador.
    pub invited: &'a BTreeSet<SupplierId>,
    /// Liga a descoberta por geolocalização (só Premium aparece).
    pub discovery: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchReason {
    Invited,
    Discovered,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub supplier: SupplierId,
    pub reason: MatchReason,
    pub distance_km: f64,
}

/// Lista os fornecedores aptos a receber a cotação, convidados primeiro e
/// depois os descobertos, cada grupo do mais próximo ao mais distante.
pub fn eligible_suppliers(req: &MatchRequest<'_>, suppliers: &[Supplier]) -> Vec<Match> {
    let mut out: Vec<Match> = suppliers
        .iter()
        .filter(|s| s.active && s.categories.contains(req.category))
        .filter_map(|s| {
            let d = s.location.distance_km(req.buyer_location);
            if req.invited.contains(&s.id) {
                Some(Match {
                    supplier: s.id,
                    reason: MatchReason::Invited,
                    distance_km: d,
                })
            } else if req.discovery && s.plan == Plan::Premium && d <= s.service_radius_km {
                Some(Match {
                    supplier: s.id,
                    reason: MatchReason::Discovered,
                    distance_km: d,
                })
            } else {
                None
            }
        })
        .collect();
    out.sort_by(|a, b| {
        let ra = a.reason != MatchReason::Invited;
        let rb = b.reason != MatchReason::Invited;
        ra.cmp(&rb)
            .then(a.distance_km.total_cmp(&b.distance_km))
            .then(a.supplier.cmp(&b.supplier))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sup(id: u64, cat: &str, lat: f64, plan: Plan) -> Supplier {
        Supplier {
            id: SupplierId(id),
            categories: [cat.to_string()].into(),
            location: GeoPoint { lat, lon: -48.5 },
            service_radius_km: 100.0,
            plan,
            active: true,
        }
    }

    #[test]
    fn haversine_one_degree_latitude() {
        let a = GeoPoint { lat: 0.0, lon: 0.0 };
        let b = GeoPoint { lat: 1.0, lon: 0.0 };
        assert!((a.distance_km(b) - 111.19).abs() < 0.1);
    }

    #[test]
    fn invited_first_then_premium_in_radius() {
        let buyer = GeoPoint {
            lat: -27.6,
            lon: -48.5,
        };
        let suppliers = vec![
            sup(1, "eletrico", -27.7, Plan::Basic),    // convidado
            sup(2, "eletrico", -27.65, Plan::Premium), // descoberto, perto
            sup(3, "eletrico", -27.62, Plan::Basic),   // básico não convidado: fora
            sup(4, "eletrico", -30.0, Plan::Premium),  // fora do raio
            sup(5, "alimentos", -27.6, Plan::Premium), // outra categoria
        ];
        let invited: BTreeSet<_> = [SupplierId(1)].into();
        let req = MatchRequest {
            category: "eletrico",
            buyer_location: buyer,
            invited: &invited,
            discovery: true,
        };
        let ids: Vec<_> = eligible_suppliers(&req, &suppliers)
            .iter()
            .map(|m| m.supplier.0)
            .collect();
        assert_eq!(ids, vec![1, 2]);
    }

    #[test]
    fn discovery_off_only_invited() {
        let buyer = GeoPoint {
            lat: -27.6,
            lon: -48.5,
        };
        let suppliers = vec![sup(2, "eletrico", -27.65, Plan::Premium)];
        let invited = BTreeSet::new();
        let req = MatchRequest {
            category: "eletrico",
            buyer_location: buyer,
            invited: &invited,
            discovery: false,
        };
        assert!(eligible_suppliers(&req, &suppliers).is_empty());
    }
}
