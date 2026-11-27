//! Trilha de auditoria e custo de IA.
//!
//! Cada evento (chamada ao modelo, ferramenta, decisão, memória) vira um
//! registro encadeado: `hash = sha256(hash_anterior | seq | instante | evento)`.
//! Alterar ou apagar qualquer registro quebra a cadeia, e `verificar_cadeia`
//! aponta onde.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const HASH_INICIAL: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evento {
    /// `chamada_modelo`, `ferramenta`, `aprovacao`, `memoria`.
    pub tipo: String,
    /// Slug do agente ou `humano`.
    pub agente: String,
    pub detalhes: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registro {
    pub seq: u64,
    pub instante_ms: f64,
    pub evento: Evento,
    pub hash_anterior: String,
    pub hash: String,
}

#[allow(async_fn_in_trait)]
pub trait Auditor {
    async fn auditar(&self, evento: Evento) -> Result<(), String>;
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hash de um registro a partir do anterior. O JSON do evento é serializado
/// com chaves ordenadas (serde_json usa BTreeMap), então é estável.
pub fn hash_registro(hash_anterior: &str, seq: u64, instante_ms: f64, evento: &Evento) -> String {
    let corpo = serde_json::to_string(evento).expect("evento serializável");
    let mut h = Sha256::new();
    h.update(hash_anterior.as_bytes());
    h.update(b"|");
    h.update(seq.to_string().as_bytes());
    h.update(b"|");
    h.update(format!("{instante_ms:.0}").as_bytes());
    h.update(b"|");
    h.update(corpo.as_bytes());
    hex(&h.finalize())
}

pub fn encadear(anterior: Option<&Registro>, instante_ms: f64, evento: Evento) -> Registro {
    let (seq, prev) = match anterior {
        Some(r) => (r.seq + 1, r.hash.clone()),
        None => (1, HASH_INICIAL.to_string()),
    };
    let hash = hash_registro(&prev, seq, instante_ms, &evento);
    Registro {
        seq,
        instante_ms,
        evento,
        hash_anterior: prev,
        hash,
    }
}

/// Confere uma sequência contínua de registros. `Err(seq)` aponta o primeiro
/// registro adulterado, fora de ordem ou desligado do anterior.
pub fn verificar_cadeia(registros: &[Registro]) -> Result<u64, u64> {
    let mut prev = HASH_INICIAL.to_string();
    for (esperado, r) in (1u64..).zip(registros.iter()) {
        if r.seq != esperado || r.hash_anterior != prev {
            return Err(r.seq);
        }
        if hash_registro(&prev, r.seq, r.instante_ms, &r.evento) != r.hash {
            return Err(r.seq);
        }
        prev = r.hash.clone();
    }
    Ok(registros.len() as u64)
}

/// Custo de uma chamada em nanodólares (1 USD = 1e9), pela tabela de preço
/// publicada do modelo. Modelo desconhecido: `None` (registrado sem custo).
pub fn custo_nano_usd(modelo: &str, uso: &Value) -> Option<u64> {
    // nanodólares por token: entrada, saída, leitura de cache, escrita de cache (5 min)
    let (inp, out, cr, cw) = match modelo {
        "claude-opus-5-5" => (4_000u64, 20_000u64, 200u64, 5_000u64),
        _ => return None,
    };
    let n = |k: &str| uso[k].as_u64().unwrap_or(0);
    Some(
        n("input_tokens") * inp
            + n("output_tokens") * out
            + n("cache_read_input_tokens") * cr
            + n("cache_creation_input_tokens") * cw,
    )
}

/// Formata nanodólares como "US$ 0,0123".
pub fn usd(nano: u64) -> String {
    let dez_mil = (nano + 50_000) / 100_000; // décimos de milésimo de dólar
    format!("US$ {},{:04}", dez_mil / 10_000, dez_mil % 10_000)
}

/// Data UTC (AAAA-MM-DD) a partir de milissegundos desde 1970.
pub fn dia_utc(ms: f64) -> String {
    let dias = (ms / 86_400_000.0).floor() as i64;
    // algoritmo de Howard Hinnant (civil_from_days)
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(i: u64) -> Evento {
        Evento {
            tipo: "ferramenta".into(),
            agente: "procurement".into(),
            detalhes: json!({"i": i}),
        }
    }

    fn cadeia(n: u64) -> Vec<Registro> {
        let mut v: Vec<Registro> = Vec::new();
        for i in 0..n {
            let r = encadear(v.last(), 1_000.0 + i as f64, ev(i));
            v.push(r);
        }
        v
    }

    #[test]
    fn utc_day() {
        assert_eq!(dia_utc(0.0), "1970-01-01");
        assert_eq!(dia_utc(1_795_814_617_476.0), "2026-11-27");
        assert_eq!(dia_utc(951_782_400_000.0), "2000-02-29");
    }

    #[test]
    fn chain_verifies() {
        let c = cadeia(5);
        assert_eq!(c[0].hash_anterior, HASH_INICIAL);
        assert_eq!(c[4].seq, 5);
        assert_eq!(verificar_cadeia(&c), Ok(5));
    }

    #[test]
    fn tampering_is_detected() {
        let mut c = cadeia(5);
        c[2].evento.detalhes = json!({"i": 999});
        assert_eq!(verificar_cadeia(&c), Err(3));

        let mut c = cadeia(5);
        c.remove(1);
        assert_eq!(verificar_cadeia(&c), Err(3));

        let mut c = cadeia(3);
        c[1].instante_ms += 1.0;
        assert_eq!(verificar_cadeia(&c), Err(2));
    }

    #[test]
    fn cost_matches_price_table() {
        // 1M entrada + 1M saída no Opus 5.5 = US$ 4 + US$ 20
        let uso = json!({"input_tokens": 1_000_000, "output_tokens": 1_000_000});
        assert_eq!(
            custo_nano_usd("claude-opus-5-5", &uso),
            Some(24_000_000_000)
        );
        assert_eq!(usd(24_000_000_000), "US$ 24,0000");
        // chamada real medida: 7311 entrada, 944 saída
        let uso = json!({"input_tokens": 7311, "output_tokens": 944});
        assert_eq!(
            usd(custo_nano_usd("claude-opus-5-5", &uso).unwrap()),
            "US$ 0,0481"
        );
        assert_eq!(custo_nano_usd("outro", &uso), None);
    }
}
