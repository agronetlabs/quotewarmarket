//! Durable Object da memória empresarial (instância única "global").
//!
//! Guarda as lembranças; quem pode ler ou gravar em cada diretoria é
//! decidido antes, em `qwm_agents::memoria`, e aqui só chega pedido permitido.

use qwm_agents::Lembranca;
use serde::Deserialize;
use serde_json::json;
use worker::*;

#[durable_object]
pub struct Memoria {
    state: State,
}

#[derive(Deserialize)]
struct CarregarIn {
    diretorias: Vec<String>,
}

impl DurableObject for Memoria {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let st = self.state.storage();
        let path = req.path();
        match (req.method(), path.as_str()) {
            (Method::Post, "/gravar") => {
                let mut l: Lembranca = req.json().await?;
                if !qwm_agents::memoria::DIRETORIAS.contains(&l.diretoria.as_str()) {
                    return Ok(Response::from_json(&json!({"erro": "diretoria inválida"}))?
                        .with_status(400));
                }
                let seq: u64 = st.get("seq").await?.unwrap_or(0) + 1;
                st.put("seq", seq).await?;
                l.id = format!("mem_{seq:06}");
                l.criado_em_ms = Date::now().as_millis() as f64;
                st.put(&format!("mem:{}", l.id), &l).await?;
                Response::from_json(&l)
            }
            (Method::Post, "/carregar") => {
                let c: CarregarIn = req.json().await?;
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("mem:"))
                    .await?;
                let mut out: Vec<Lembranca> = Vec::new();
                for v in mapa.values() {
                    let l: Lembranca = serde_wasm_bindgen::from_value(v?)?;
                    if c.diretorias.contains(&l.diretoria) {
                        out.push(l);
                    }
                }
                Response::from_json(&json!({"lembrancas": out}))
            }
            _ => Ok(
                Response::from_json(&json!({"erro": "rota interna desconhecida"}))?
                    .with_status(404),
            ),
        }
    }
}
