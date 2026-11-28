//! Varredura diária do PNCP e Durable Object que guarda as oportunidades.
//!
//! A varredura não usa IA: consulta `contratacoes/proposta` (só licitações com
//! proposta aberta), filtra e pontua com `qwm_agents::oportunidades` e grava.
//! Configuração pelas variáveis do Worker (`QWM_PNCP_*`).

use crate::FetchHttp;
use qwm_agents::audit::{self, Evento};
use qwm_agents::http::{Http, HttpRequest, Method as HMethod};
use qwm_agents::oportunidades::{self as op, Filtro, Oportunidade};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use worker::*;

const BASE: &str = "https://pncp.gov.br/api/consulta/v1/contratacoes/proposta";
const MAX_PAGINAS: u32 = 40;

#[derive(Serialize, Deserialize, Clone)]
struct Guardada {
    oportunidade: Oportunidade,
    vista_primeiro_em: String,
    vista_ultimo_em: String,
    /// Id da última varredura que viu esta oportunidade (instante em ms).
    #[serde(default)]
    varredura_id: String,
}

fn var(env: &Env, nome: &str, padrao: &str) -> String {
    env.var(nome)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| padrao.to_string())
}

/// Roda a varredura e devolve o resumo. Usada pelo agendamento e pela rota manual.
pub async fn varrer(env: &Env) -> std::result::Result<Value, String> {
    let filtro = Filtro {
        palavras: Filtro::palavras_de(&var(env, "QWM_PNCP_PALAVRAS", "")),
        valor_min: var(env, "QWM_PNCP_VALOR_MIN", "5000")
            .parse()
            .unwrap_or(5_000.0),
        dias_min: var(env, "QWM_PNCP_DIAS_MIN", "3").parse().unwrap_or(3),
    };
    if filtro.palavras.is_empty() {
        return Err("QWM_PNCP_PALAVRAS vazia: nada a procurar".into());
    }
    let ufs: Vec<String> = var(env, "QWM_PNCP_UFS", "SC")
        .split(',')
        .map(|s| s.trim().to_uppercase())
        .filter(|s| s.len() == 2)
        .collect();
    let modalidades: Vec<String> = var(env, "QWM_PNCP_MODALIDADES", "6")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let agora = Date::now().as_millis() as f64;
    let hoje = audit::dia_utc(agora);
    let data_final = audit::dia_utc(agora + 90.0 * 86_400_000.0).replace('-', "");
    let (mut lidas, mut paginas, mut erros) = (0u64, 0u32, Vec::<String>::new());
    let mut achadas: Vec<Oportunidade> = Vec::new();

    for uf in &ufs {
        for m in &modalidades {
            let mut pagina = 1;
            loop {
                let url = format!(
                    "{BASE}?dataFinal={data_final}&codigoModalidadeContratacao={m}&uf={uf}&pagina={pagina}&tamanhoPagina=50"
                );
                let mut resp = None;
                for tentativa in 1..=4u64 {
                    match FetchHttp
                        .send(HttpRequest {
                            method: HMethod::Get,
                            url: url.clone(),
                            headers: vec![("accept".into(), "application/json".into())],
                            body: None,
                        })
                        .await
                    {
                        Ok(r) if r.status == 429 => {
                            Delay::from(Duration::from_secs(3 * tentativa)).await
                        }
                        Ok(r) => {
                            resp = Some(r);
                            break;
                        }
                        Err(e) => {
                            erros.push(format!("{uf}/{m}/p{pagina}: {e}"));
                            break;
                        }
                    }
                }
                let Some(r) = resp else { break };
                paginas += 1;
                if r.status == 204 || r.body.trim().is_empty() {
                    break;
                }
                if r.status != 200 {
                    erros.push(format!("{uf}/{m}/p{pagina}: HTTP {}", r.status));
                    break;
                }
                let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
                for c in v["data"].as_array().into_iter().flatten() {
                    lidas += 1;
                    if let Some(o) = op::avaliar(c, &filtro, agora) {
                        achadas.push(o);
                    }
                }
                let total_paginas = v["totalPaginas"].as_u64().unwrap_or(0) as u32;
                if pagina >= total_paginas || pagina >= MAX_PAGINAS {
                    break;
                }
                pagina += 1;
                Delay::from(Duration::from_millis(300)).await;
            }
        }
    }
    op::ordenar(&mut achadas);

    let body =
        json!({"oportunidades": achadas, "dia": hoje, "varredura_id": format!("{agora:.0}")})
            .to_string();
    let mut r = crate::do_fetch(env, "OPORTUNIDADES", "/gravar", Method::Post, Some(body))
        .await
        .map_err(|e| e.to_string())?;
    let gravado: Value = r.json().await.map_err(|e| e.to_string())?;
    let resumo = json!({
        "dia": hoje,
        "ufs": ufs,
        "modalidades": modalidades,
        "paginas_lidas": paginas,
        "contratacoes_lidas": lidas,
        "oportunidades": achadas.len(),
        "novas": gravado["novas"],
        "erros": erros,
    });
    let ev = Evento {
        tipo: "varredura_pncp".into(),
        agente: "licitacoes".into(),
        detalhes: resumo.clone(),
    };
    use qwm_agents::audit::Auditor;
    crate::DoSink(env).auditar(ev).await?;
    Ok(resumo)
}

#[durable_object]
pub struct Oportunidades {
    state: State,
}

#[derive(Deserialize)]
struct GravarIn {
    oportunidades: Vec<Oportunidade>,
    dia: String,
    varredura_id: String,
}

impl DurableObject for Oportunidades {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let st = self.state.storage();
        let path = req.path();
        match (req.method(), path.as_str()) {
            (Method::Post, "/gravar") => {
                let g: GravarIn = req.json().await?;
                let mut novas = 0;
                for o in g.oportunidades {
                    let chave = format!("op:{}", o.numero_controle_pncp);
                    let antiga: Option<Guardada> = st.get(&chave).await?;
                    let primeiro = match antiga {
                        Some(a) => a.vista_primeiro_em,
                        None => {
                            novas += 1;
                            g.dia.clone()
                        }
                    };
                    st.put(
                        &chave,
                        &Guardada {
                            oportunidade: o,
                            vista_primeiro_em: primeiro,
                            vista_ultimo_em: g.dia.clone(),
                            varredura_id: g.varredura_id.clone(),
                        },
                    )
                    .await?;
                }
                st.put("ultima_varredura", &g.dia).await?;
                st.put("ultima_varredura_id", &g.varredura_id).await?;
                Response::from_json(&json!({"novas": novas}))
            }
            (Method::Get, "/listar") => {
                let url = req.url()?;
                let q = |k: &str| {
                    url.query_pairs()
                        .find(|(a, _)| a == k)
                        .map(|(_, v)| v.to_string())
                };
                let min_dias: i64 = q("dias_min").and_then(|v| v.parse().ok()).unwrap_or(0);
                let so_novas_desde = q("desde");
                let todas = q("todas").as_deref() == Some("1");
                let ultima_id: Option<String> = st.get("ultima_varredura_id").await?;
                let limite: usize = q("limite")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(100)
                    .min(1000);
                let agora = Date::now().as_millis() as f64;
                let mapa = st
                    .list_with_options(ListOptions::new().prefix("op:"))
                    .await?;
                let mut lista: Vec<Value> = Vec::new();
                for v in mapa.values() {
                    let mut g: Guardada = serde_wasm_bindgen::from_value(v?)?;
                    // recalcula os dias restantes para hoje; encerradas saem da lista
                    let Some(fim) = op::ms_de_iso_brasilia(&g.oportunidade.encerramento_propostas)
                    else {
                        continue;
                    };
                    g.oportunidade.dias_restantes = ((fim - agora) / 86_400_000.0).floor() as i64;
                    if g.oportunidade.dias_restantes < min_dias.max(0) {
                        continue;
                    }
                    // por padrão, só o que a última varredura confirmou
                    if !todas && ultima_id.as_deref().is_some_and(|u| g.varredura_id != u) {
                        continue;
                    }
                    if so_novas_desde
                        .as_deref()
                        .is_some_and(|d| g.vista_primeiro_em.as_str() < d)
                    {
                        continue;
                    }
                    lista.push(json!({"oportunidade": g.oportunidade, "vista_primeiro_em": g.vista_primeiro_em, "vista_ultimo_em": g.vista_ultimo_em}));
                }
                lista.sort_by(|a, b| {
                    b["oportunidade"]["pontos"]
                        .as_u64()
                        .cmp(&a["oportunidade"]["pontos"].as_u64())
                        .then(
                            b["oportunidade"]["valor_estimado"]
                                .as_f64()
                                .unwrap_or(0.0)
                                .total_cmp(
                                    &a["oportunidade"]["valor_estimado"].as_f64().unwrap_or(0.0),
                                ),
                        )
                });
                let total = lista.len();
                lista.truncate(limite);
                let ultima: Option<String> = st.get("ultima_varredura").await?;
                Response::from_json(
                    &json!({"ultima_varredura": ultima, "total": total, "oportunidades": lista}),
                )
            }
            _ => Ok(
                Response::from_json(&json!({"erro": "rota interna desconhecida"}))?
                    .with_status(404),
            ),
        }
    }
}
