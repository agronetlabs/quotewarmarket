//! Varredura de licitações do PNCP: filtro e pontuação, sem IA.
//!
//! Entra cada contratação com proposta aberta (endpoint `contratacoes/proposta`)
//! e sai uma [`Oportunidade`] só se: o objeto contém alguma palavra-chave, o
//! valor estimado passa do mínimo e ainda há dias suficientes até o fim do
//! prazo de proposta. Determinístico e testável; nenhum token gasto.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filtro {
    /// Palavras ou expressões; comparação sem acento e sem maiúsculas.
    pub palavras: Vec<String>,
    /// Valor estimado mínimo em reais. Contratação sem valor informado passa.
    pub valor_min: f64,
    /// Dias mínimos até o encerramento das propostas.
    pub dias_min: i64,
}

impl Filtro {
    /// Lista separada por vírgula (formato das variáveis do Worker).
    pub fn palavras_de(texto: &str) -> Vec<String> {
        texto
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Oportunidade {
    pub numero_controle_pncp: String,
    pub objeto: String,
    pub orgao: String,
    pub uf: String,
    pub municipio: String,
    pub modalidade: String,
    pub valor_estimado: Option<f64>,
    /// Como o PNCP publica (horário de Brasília), ex.: 2026-12-08T08:30:00.
    pub encerramento_propostas: String,
    pub dias_restantes: i64,
    pub link_sistema_origem: Option<String>,
    pub palavras_encontradas: Vec<String>,
    pub pontos: u32,
}

pub(crate) fn normalizar(s: &str) -> String {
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

/// Dias desde 1970-01-01 (algoritmo de Howard Hinnant, days_from_civil).
fn dias_desde_epoca(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "AAAA-MM-DDTHH:MM:SS" no horário de Brasília (UTC-3) para milissegundos UTC.
pub fn ms_de_iso_brasilia(s: &str) -> Option<f64> {
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi) = (num(11, 13).unwrap_or(0), num(14, 16).unwrap_or(0));
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let seg = dias_desde_epoca(y, m, d) * 86_400 + (h + 3) * 3_600 + mi * 60;
    Some(seg as f64 * 1000.0)
}

fn texto(c: &Value, caminho: &[&str]) -> String {
    let mut v = c;
    for p in caminho {
        v = &v[*p];
    }
    v.as_str().unwrap_or("").to_string()
}

/// A palavra (já normalizada) aparece inteira no texto? Aceita plural
/// ("cabo" casa "cabos", "material eletrico" casa "materiais"? não: só sufixo
/// s/es). Evita "epi" dentro de "repintura" e "cabo" dentro de "acabamento".
pub fn contem_palavra(texto: &str, palavra: &str) -> bool {
    if palavra.is_empty() {
        return false;
    }
    let t = texto.as_bytes();
    let mut inicio = 0;
    while let Some(pos) = texto[inicio..].find(palavra) {
        let i = inicio + pos;
        let antes_ok = i == 0 || !t[i - 1].is_ascii_alphanumeric();
        let resto = &texto[i + palavra.len()..];
        let fim = if resto.starts_with("es")
            && !resto[2..].starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            2
        } else if resto.starts_with('s')
            && !resto[1..].starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            1
        } else {
            0
        };
        let depois_ok = !resto[fim..].starts_with(|c: char| c.is_ascii_alphanumeric());
        if antes_ok && depois_ok {
            return true;
        }
        inicio = i + 1;
        while !texto.is_char_boundary(inicio) {
            inicio += 1;
        }
    }
    false
}

/// Avalia uma contratação do PNCP contra o filtro. `None` = descartada.
pub fn avaliar(c: &Value, f: &Filtro, agora_ms: f64) -> Option<Oportunidade> {
    let objeto = texto(c, &["objetoCompra"]);
    let obj_n = normalizar(&objeto);
    let encontradas: Vec<String> = f
        .palavras
        .iter()
        .filter(|p| contem_palavra(&obj_n, &normalizar(p)))
        .cloned()
        .collect();
    if encontradas.is_empty() {
        return None;
    }
    let valor = c["valorTotalEstimado"].as_f64();
    if valor.is_some_and(|v| v < f.valor_min) {
        return None;
    }
    let encerramento = texto(c, &["dataEncerramentoProposta"]);
    let fim = ms_de_iso_brasilia(&encerramento)?;
    let dias = ((fim - agora_ms) / 86_400_000.0).floor() as i64;
    if dias < f.dias_min {
        return None;
    }
    let pontos_valor = match valor {
        Some(v) if v >= 100_000.0 => 3,
        Some(v) if v >= 20_000.0 => 2,
        _ => 1,
    };
    let pontos_prazo = if dias >= 7 { 2 } else { 1 };
    Some(Oportunidade {
        numero_controle_pncp: texto(c, &["numeroControlePNCP"]),
        objeto,
        orgao: texto(c, &["orgaoEntidade", "razaoSocial"]),
        uf: texto(c, &["unidadeOrgao", "ufSigla"]),
        municipio: texto(c, &["unidadeOrgao", "municipioNome"]),
        modalidade: texto(c, &["modalidadeNome"]),
        valor_estimado: valor,
        encerramento_propostas: encerramento,
        dias_restantes: dias,
        link_sistema_origem: c["linkSistemaOrigem"].as_str().map(str::to_string),
        pontos: 10 * encontradas.len() as u32 + pontos_valor + pontos_prazo,
        palavras_encontradas: encontradas,
    })
}

/// Onde ficam as oportunidades guardadas pela varredura (Durable Object no Worker).
#[allow(async_fn_in_trait)]
pub trait OportunidadeStore {
    /// Oportunidades da última varredura com pelo menos `dias_min` dias de prazo,
    /// da mais para a menos relevante. Devolve também a data da varredura.
    async fn listar_oportunidades(
        &self,
        dias_min: i64,
        limite: usize,
    ) -> Result<(Option<String>, Vec<Oportunidade>), String>;
}

/// Ordena da mais para a menos relevante (pontos, depois maior valor).
pub fn ordenar(v: &mut [Oportunidade]) {
    v.sort_by(|a, b| {
        b.pontos.cmp(&a.pontos).then(
            b.valor_estimado
                .unwrap_or(0.0)
                .total_cmp(&a.valor_estimado.unwrap_or(0.0)),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agora() -> f64 {
        // 2026-11-28 00:00 de Brasília
        ms_de_iso_brasilia("2026-11-28T00:00:00").unwrap()
    }

    fn filtro() -> Filtro {
        Filtro {
            palavras: Filtro::palavras_de("material elétrico, cabo, gêneros alimentícios"),
            valor_min: 5_000.0,
            dias_min: 3,
        }
    }

    fn c(objeto: &str, valor: Option<f64>, fim: &str) -> Value {
        json!({
            "numeroControlePNCP": "83102442000176-1-000066/2026",
            "objetoCompra": objeto,
            "valorTotalEstimado": valor,
            "dataEncerramentoProposta": fim,
            "orgaoEntidade": {"razaoSocial": "Prefeitura"},
            "unidadeOrgao": {"ufSigla": "SC", "municipioNome": "Florianópolis"},
            "modalidadeNome": "Pregão - Eletrônico",
        })
    }

    #[test]
    fn brasilia_time_to_utc() {
        assert_eq!(
            ms_de_iso_brasilia("1970-01-01T00:00:00"),
            Some(3.0 * 3_600_000.0)
        );
        assert!(ms_de_iso_brasilia("lixo").is_none());
        assert!(ms_de_iso_brasilia("2026-13-01T00:00:00").is_none());
    }

    #[test]
    fn keeps_matching_open_and_big_enough() {
        let o = avaliar(
            &c(
                "AQUISIÇÃO DE MATERIAL ELÉTRICO E CABOS",
                Some(150_000.0),
                "2026-12-08T08:30:00",
            ),
            &filtro(),
            agora(),
        )
        .unwrap();
        assert_eq!(o.palavras_encontradas, vec!["material elétrico", "cabo"]);
        assert_eq!(o.dias_restantes, 10);
        assert_eq!(o.pontos, 20 + 3 + 2);
        assert_eq!(o.uf, "SC");
    }

    #[test]
    fn discards_by_keyword_value_and_deadline() {
        let f = filtro();
        assert!(
            avaliar(
                &c("Serviços de limpeza", Some(1e6), "2026-12-20T08:00:00"),
                &f,
                agora()
            )
            .is_none()
        );
        assert!(
            avaliar(
                &c("Aquisição de cabos", Some(4_999.0), "2026-12-20T08:00:00"),
                &f,
                agora()
            )
            .is_none()
        );
        assert!(
            avaliar(
                &c("Aquisição de cabos", Some(9_000.0), "2026-11-30T08:00:00"),
                &f,
                agora()
            )
            .is_none()
        );
        // sem valor informado passa no filtro de valor
        assert!(
            avaliar(
                &c("Aquisição de cabos", None, "2026-12-20T08:00:00"),
                &f,
                agora()
            )
            .is_some()
        );
    }

    #[test]
    fn whole_words_with_plural() {
        assert!(contem_palavra("aquisicao de cabos e fios", "cabo"));
        assert!(contem_palavra("compra de epi.", "epi"));
        assert!(contem_palavra("lampadas led", "lampada"));
        assert!(contem_palavra("disjuntores bipolares", "disjuntor"));
        assert!(!contem_palavra("servicos de repintura", "epi"));
        assert!(!contem_palavra("acabamento fino", "cabo"));
        assert!(!contem_palavra("tintas e vernizes", "tin"));
        assert!(contem_palavra(
            "material eletrico diverso",
            "material eletrico"
        ));
    }

    #[test]
    fn ordering() {
        let f = filtro();
        let mut v = vec![
            avaliar(
                &c("cabos", Some(10_000.0), "2026-12-20T08:00:00"),
                &f,
                agora(),
            )
            .unwrap(),
            avaliar(
                &c(
                    "material elétrico e cabos",
                    Some(10_000.0),
                    "2026-12-20T08:00:00",
                ),
                &f,
                agora(),
            )
            .unwrap(),
        ];
        ordenar(&mut v);
        assert_eq!(v[0].palavras_encontradas.len(), 2);
    }
}
