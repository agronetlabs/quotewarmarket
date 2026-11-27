//! Durable Object com a fila de aprovação (uma instância global, "global").
//!
//! Cada pedido fica em `apr:<id>` com histórico de decisão. Só pedidos
//! `pendente` podem ser decididos; a decisão é registrada com quem e quando.

use qwm_agents::{Aprovacao, Decisao};
use serde::{Deserialize, Serialize};
use serde_json::json;
use worker::*;

#[derive(Serialize, Deserialize, Clone)]
struct Registro {
    aprovacao: Aprovacao,
    criado_em_ms: f64,
    decidido_por: Option<String>,
    decidido_em_ms: Option<f64>,
}

/// Registro em formato plano: campos da aprovação + datas e quem decidiu.
fn plano(r: &Registro) -> Result<serde_json::Value> {
    let mut v = serde_json::to_value(&r.aprovacao)?;
    if let Some(o) = v.as_object_mut() {
        o.insert("criado_em_ms".into(), json!(r.criado_em_ms));
        o.insert("decidido_por".into(), json!(r.decidido_por));
        o.insert("decidido_em_ms".into(), json!(r.decidido_em_ms));
    }
    Ok(v)
}

#[derive(Deserialize)]
struct DecisaoIn {
    decisao: Decisao,
    por: String,
}

#[durable_object]
pub struct Aprovacoes {
    state: State,
}

impl DurableObject for Aprovacoes {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let storage = self.state.storage();
        let path = req.path();
        match (req.method(), path.as_str()) {
            (Method::Post, "/registrar") => {
                let mut a: Aprovacao = req.json().await?;
                let seq: u64 = storage.get("seq").await?.unwrap_or(0) + 1;
                storage.put("seq", seq).await?;
                a.id = format!("apr_{seq:06}");
                let reg = Registro {
                    aprovacao: a.clone(),
                    criado_em_ms: Date::now().as_millis() as f64,
                    decidido_por: None,
                    decidido_em_ms: None,
                };
                storage.put(&format!("apr:{}", a.id), &reg).await?;
                Response::from_json(&a)
            }
            (Method::Get, "/listar") => {
                let filtro = req
                    .url()?
                    .query_pairs()
                    .find(|(k, _)| k == "status")
                    .map(|(_, v)| v.to_string());
                let mapa = storage
                    .list_with_options(ListOptions::new().prefix("apr:"))
                    .await?;
                let mut itens = Vec::new();
                for v in mapa.values() {
                    let reg: Registro = serde_wasm_bindgen::from_value(v?)?;
                    let st = serde_json::to_value(reg.aprovacao.decisao)?;
                    if filtro.as_deref().is_none_or(|f| st == f) {
                        itens.push(plano(&reg)?);
                    }
                }
                Response::from_json(&json!({"aprovacoes": itens}))
            }
            (Method::Post, p) if p.starts_with("/decidir/") => {
                let id = &p["/decidir/".len()..];
                let Ok(d) = req.json::<DecisaoIn>().await else {
                    return Ok(Response::from_json(&json!({"erro": "corpo deve ser {\"decisao\": \"aprovado\"|\"rejeitado\", \"por\": \"nome\"}"}))?.with_status(400));
                };
                if !matches!(d.decisao, Decisao::Aprovado | Decisao::Rejeitado)
                    || d.por.trim().is_empty()
                {
                    return Ok(Response::from_json(&json!({"erro": "decisão deve ser aprovado ou rejeitado, com quem decidiu"}))?.with_status(400));
                }
                let chave = format!("apr:{id}");
                let Some(mut reg) = storage.get::<Registro>(&chave).await? else {
                    return Ok(
                        Response::from_json(&json!({"erro": "pedido não encontrado"}))?
                            .with_status(404),
                    );
                };
                if reg.aprovacao.decisao != Decisao::Pendente {
                    return Ok(Response::from_json(
                        &json!({"erro": "pedido já decidido", "pedido": plano(&reg)?}),
                    )?
                    .with_status(409));
                }
                reg.aprovacao.decisao = d.decisao;
                reg.decidido_por = Some(d.por);
                reg.decidido_em_ms = Some(Date::now().as_millis() as f64);
                storage.put(&chave, &reg).await?;
                Response::from_json(&plano(&reg)?)
            }
            _ => Ok(
                Response::from_json(&json!({"erro": "rota interna desconhecida"}))?
                    .with_status(404),
            ),
        }
    }
}
