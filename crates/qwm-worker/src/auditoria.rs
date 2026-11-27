//! Durable Object da trilha de auditoria (instância única "global").
//!
//! Só aceita acréscimo: não existe rota para alterar ou apagar registro.
//! Cada registro é encadeado ao anterior por SHA-256 (`qwm_agents::audit`).
//! O Durable Object processa um pedido por vez, então a cadeia não bifurca.

use qwm_agents::audit::{self, Evento, Registro};
use serde_json::{Value, json};
use worker::*;

#[durable_object]
pub struct Auditoria {
    state: State,
}

fn chave(seq: u64) -> String {
    format!("evt:{seq:012}")
}

impl DurableObject for Auditoria {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let st = self.state.storage();
        let path = req.path();
        match (req.method(), path.as_str()) {
            (Method::Post, "/registrar") => {
                let evento: Evento = req.json().await?;
                let ultimo: Option<Registro> = st.get("ultimo").await?;
                let reg = audit::encadear(ultimo.as_ref(), Date::now().as_millis() as f64, evento);
                st.put(&chave(reg.seq), &reg).await?;
                st.put("ultimo", &reg).await?;
                if reg.evento.tipo == "chamada_modelo"
                    && let Some(c) = reg.evento.detalhes["custo_nano_usd"].as_u64()
                {
                    let ag = &reg.evento.agente;
                    for k in [
                        format!("custo:{ag}"),
                        format!("custo_dia:{}:{ag}", audit::dia_utc(reg.instante_ms)),
                    ] {
                        let atual: u64 = st.get(&k).await?.unwrap_or(0);
                        st.put(&k, atual + c).await?;
                    }
                }
                Response::from_json(&json!({"seq": reg.seq, "hash": reg.hash}))
            }
            (Method::Get, "/listar") => {
                let url = req.url()?;
                let q = |k: &str| {
                    url.query_pairs()
                        .find(|(a, _)| a == k)
                        .and_then(|(_, v)| v.parse::<u64>().ok())
                };
                let depois = q("depois").unwrap_or(0);
                let limite = q("limite").unwrap_or(100).clamp(1, 500);
                let mapa = st
                    .list_with_options(
                        ListOptions::new()
                            .prefix("evt:")
                            .start(&chave(depois + 1))
                            .limit(limite as usize),
                    )
                    .await?;
                let mut regs: Vec<Registro> = Vec::new();
                for v in mapa.values() {
                    regs.push(serde_wasm_bindgen::from_value(v?)?);
                }
                Response::from_json(&json!({"registros": regs}))
            }
            (Method::Get, "/verificar") => {
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("evt:"))
                    .await?;
                let mut regs: Vec<Registro> = Vec::new();
                for v in mapa.values() {
                    regs.push(serde_wasm_bindgen::from_value(v?)?);
                }
                let ultimo: Option<Registro> = st.get("ultimo").await?;
                let r = audit::verificar_cadeia(&regs);
                let integro =
                    r.is_ok() && ultimo.as_ref().map(|u| u.seq) == regs.last().map(|x| x.seq);
                Response::from_json(&json!({
                    "integra": integro,
                    "registros": regs.len(),
                    "primeiro_registro_invalido": r.err(),
                    "ultimo_hash": ultimo.map(|u| u.hash),
                }))
            }
            (Method::Get, "/custos") => {
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("custo"))
                    .await?;
                let mut por_agente = serde_json::Map::new();
                let mut por_dia = serde_json::Map::new();
                for k in mapa.keys() {
                    let k: String = k?.as_string().unwrap_or_default();
                    let v: u64 = st.get(&k).await?.unwrap_or(0);
                    let item = json!({"nano_usd": v, "usd": audit::usd(v)});
                    if let Some(a) = k.strip_prefix("custo:") {
                        por_agente.insert(a.to_string(), item);
                    } else if let Some(d) = k.strip_prefix("custo_dia:") {
                        por_dia.insert(d.to_string(), item);
                    }
                }
                let total: u64 = por_agente
                    .values()
                    .filter_map(|v: &Value| v["nano_usd"].as_u64())
                    .sum();
                Response::from_json(&json!({
                    "total": {"nano_usd": total, "usd": audit::usd(total)},
                    "por_agente": por_agente,
                    "por_dia_e_agente": por_dia,
                    "observacao": "Custo da API da Claude calculado pela tabela de preço publicada; a fatura da Anthropic é a fonte oficial.",
                }))
            }
            _ => Ok(
                Response::from_json(&json!({"erro": "rota interna desconhecida"}))?
                    .with_status(404),
            ),
        }
    }
}
