//! Memória empresarial compartilhada, com permissão por diretoria.
//!
//! Cada lembrança pertence a uma diretoria. Quem lê e quem grava em cada uma
//! é decidido aqui, no código, a partir da persona; o prompt não muda isso.
//! Busca por palavras (sem acento, sem maiúsculas); embeddings ficam para
//! quando a troca de modelo for autorizada.

use crate::personas::Persona;
use serde::{Deserialize, Serialize};

pub const DIRETORIAS: [&str; 11] = [
    "geral",
    "licitacoes",
    "compras",
    "financeiro",
    "comercio_global",
    "compliance",
    "marketing",
    "tecnologia",
    "investimentos",
    "operacoes",
    "inteligencia_mercado",
];

pub const TIPOS: [&str; 4] = ["fato", "decisao", "documento", "licao"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lembranca {
    pub id: String,
    pub diretoria: String,
    pub tipo: String,
    pub titulo: String,
    pub conteudo: String,
    /// De onde veio: ferramenta, documento, ou "informado pelo CEO humano".
    pub fonte: String,
    /// Slug do agente ou `humano`.
    pub autor: String,
    pub criado_em_ms: f64,
}

#[allow(async_fn_in_trait)]
pub trait MemoryStore {
    /// Grava e devolve com id e data definitivos.
    async fn gravar(&self, l: Lembranca) -> Result<Lembranca, String>;
    /// Todas as lembranças das diretorias pedidas (a busca é feita aqui, em `buscar`).
    async fn carregar(&self, diretorias: &[String]) -> Result<Vec<Lembranca>, String>;
}

/// Diretorias que a persona pode ler.
pub fn pode_ler(p: Persona) -> Vec<&'static str> {
    match p {
        Persona::Ceo => DIRETORIAS.to_vec(),
        Persona::Procurement => vec![
            "geral",
            "compras",
            "inteligencia_mercado",
            "comercio_global",
        ],
        Persona::Licitacoes => vec!["geral", "licitacoes", "compliance", "inteligencia_mercado"],
        Persona::SupplyChain => vec![
            "geral",
            "compras",
            "comercio_global",
            "operacoes",
            "inteligencia_mercado",
        ],
        Persona::Marketing => vec!["geral", "marketing", "compliance", "inteligencia_mercado"],
        // Compliance audita tudo, menos caixa e investimentos.
        Persona::Compliance => vec![
            "geral",
            "licitacoes",
            "compras",
            "comercio_global",
            "compliance",
            "marketing",
            "tecnologia",
            "operacoes",
            "inteligencia_mercado",
        ],
        Persona::Financeiro => vec![
            "geral",
            "financeiro",
            "compras",
            "marketing",
            "investimentos",
        ],
    }
}

/// Diretorias em que a persona pode gravar.
pub fn pode_gravar(p: Persona) -> Vec<&'static str> {
    match p {
        Persona::Ceo => DIRETORIAS.to_vec(),
        Persona::Procurement => vec!["compras"],
        Persona::Licitacoes => vec!["licitacoes"],
        Persona::SupplyChain => vec!["operacoes"],
        Persona::Marketing => vec!["marketing"],
        Persona::Compliance => vec!["compliance"],
        Persona::Financeiro => vec!["financeiro"],
    }
}

fn normalizar(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

fn termos(s: &str) -> Vec<String> {
    normalizar(s)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(str::to_string)
        .collect()
}

/// Ordena por relevância: termos da consulta presentes no título valem 3,
/// no conteúdo valem 1. Empate: mais recente primeiro. Sem termo em comum, fica de fora.
pub fn buscar(lembrancas: Vec<Lembranca>, consulta: &str, limite: usize) -> Vec<Lembranca> {
    let q = termos(consulta);
    let mut pontuadas: Vec<(u32, Lembranca)> = lembrancas
        .into_iter()
        .filter_map(|l| {
            if q.is_empty() {
                return Some((0, l));
            }
            let (t, c) = (normalizar(&l.titulo), normalizar(&l.conteudo));
            let pts: u32 = q
                .iter()
                .map(|w| 3 * t.contains(w.as_str()) as u32 + c.contains(w.as_str()) as u32)
                .sum();
            (pts > 0).then_some((pts, l))
        })
        .collect();
    pontuadas.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.criado_em_ms.total_cmp(&a.1.criado_em_ms))
    });
    pontuadas.into_iter().take(limite).map(|(_, l)| l).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(id: &str, dir: &str, titulo: &str, conteudo: &str, t: f64) -> Lembranca {
        Lembranca {
            id: id.into(),
            diretoria: dir.into(),
            tipo: "fato".into(),
            titulo: titulo.into(),
            conteudo: conteudo.into(),
            fonte: "teste".into(),
            autor: "humano".into(),
            criado_em_ms: t,
        }
    }

    #[test]
    fn permissions_are_scoped() {
        assert!(pode_ler(Persona::Ceo).contains(&"financeiro"));
        assert!(!pode_ler(Persona::Procurement).contains(&"financeiro"));
        assert!(!pode_ler(Persona::Licitacoes).contains(&"compras"));
        assert_eq!(pode_gravar(Persona::Procurement), vec!["compras"]);
        for p in Persona::TODAS {
            assert!(pode_gravar(p).iter().all(|d| pode_ler(p).contains(d)));
            assert!(pode_ler(p).iter().all(|d| DIRETORIAS.contains(d)));
        }
    }

    #[test]
    fn search_ignores_accents_and_ranks_title_first() {
        let base = vec![
            l(
                "1",
                "compras",
                "Fornecedor de cabos",
                "Alfa entrega cabo elétrico em 5 dias",
                1.0,
            ),
            l(
                "2",
                "compras",
                "Política de frete",
                "Frete acima de R$ 150 anula compra fragmentada de cabos",
                2.0,
            ),
            l("3", "compras", "Merenda", "Arroz e feijão", 3.0),
        ];
        let r = buscar(base.clone(), "CABOS eletricos", 5);
        assert_eq!(
            r.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            vec!["1", "2"]
        );
        assert!(buscar(base.clone(), "xyz inexistente", 5).is_empty());
        assert_eq!(buscar(base, "", 2).len(), 2);
    }
}
