//! Esteira orgânica de ofertas de afiliado para a Página do Facebook.
//!
//! Regras (todas no código, nenhuma no prompt):
//! - Toda publicação leva o aviso de link de afiliado (Conar): se o texto
//!   gerado não tiver, o código acrescenta.
//! - Preço e desconto são calculados aqui, em centavos; o texto gerado não
//!   pode trazer outro valor em reais além dos da oferta.
//! - Uma mesma oferta (mesmo link) não entra duas vezes.
//! - Publicação só na Página, pela API oficial, respeitando intervalo mínimo
//!   e máximo por dia; sem grupos, sem perfis pessoais.

use crate::Backend;
use crate::audit::{Evento, custo_nano_usd};
use crate::claude::{API_URL, API_VERSION, AgentConfig};
use crate::http::{Http, HttpRequest, Method};
use crate::tools::brl;
use qwm_core::Cents;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const AVISO_AFILIADO: &str =
    "Link de afiliado: posso receber comissão pelas compras feitas por ele.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OfertaIn {
    pub titulo: String,
    pub preco_antigo_centavos: Option<Cents>,
    pub preco_centavos: Cents,
    pub link_afiliado: String,
    pub imagem_url: Option<String>,
    /// Detalhes reais para a IA usar (frete, parcelamento, especificações).
    #[serde(default)]
    pub detalhes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusOferta {
    AguardandoRevisao,
    Aprovada,
    Rejeitada,
    Publicada,
    Simulada,
    Falhou,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Oferta {
    pub id: String,
    pub entrada: OfertaIn,
    pub desconto_pct: Option<u32>,
    pub variacoes: Vec<String>,
    pub escolhida: Option<usize>,
    pub status: StatusOferta,
    pub criada_em_ms: f64,
    pub aprovada_por: Option<String>,
    pub publicada_em_ms: Option<f64>,
    pub id_post: Option<String>,
    pub erro: Option<String>,
}

/// Valida a entrada. Link precisa ser https; preço positivo; preço antigo,
/// se houver, maior que o atual.
pub fn validar(o: &OfertaIn) -> Result<(), String> {
    if o.titulo.trim().is_empty() || o.titulo.len() > 300 {
        return Err("título vazio ou longo demais".into());
    }
    if o.preco_centavos <= 0 {
        return Err("preço deve ser positivo".into());
    }
    if o.preco_antigo_centavos
        .is_some_and(|a| a <= o.preco_centavos)
    {
        return Err("preço antigo deve ser maior que o preço atual".into());
    }
    if !o.link_afiliado.starts_with("https://") || o.link_afiliado.contains(char::is_whitespace) {
        return Err("link de afiliado deve ser uma URL https".into());
    }
    if o.imagem_url
        .as_deref()
        .is_some_and(|u| !u.starts_with("https://"))
    {
        return Err("imagem deve ser URL https".into());
    }
    Ok(())
}

/// Desconto inteiro em %, arredondado para baixo (nunca exagera).
pub fn desconto_pct(o: &OfertaIn) -> Option<u32> {
    let antigo = o.preco_antigo_centavos?;
    Some((((antigo - o.preco_centavos) as i128 * 100) / antigo as i128) as u32)
}

/// Chave de duplicidade: link sem parâmetros de rastreio comuns.
pub fn chave_duplicidade(link: &str) -> String {
    let base = link.split('#').next().unwrap_or(link);
    let (caminho, query) = base.split_once('?').unwrap_or((base, ""));
    let mut params: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && !p.starts_with("utm_") && !p.starts_with("fbclid"))
        .collect();
    params.sort_unstable();
    format!(
        "{}?{}",
        caminho.trim_end_matches('/').to_lowercase(),
        params.join("&")
    )
}

/// Valores em reais que aparecem no texto ("R$ 1.234,56" vira 123456 centavos).
pub fn valores_em_reais(texto: &str) -> Vec<Cents> {
    let mut out = Vec::new();
    for (i, _) in texto.match_indices("R$") {
        let resto = texto[i + 2..].trim_start();
        let num: String = resto
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
            .collect();
        let num = num.trim_end_matches(['.', ',']);
        if num.is_empty() {
            continue;
        }
        let (inteiro, frac) = match num.rsplit_once(',') {
            Some((a, b)) if b.len() == 2 => (a.replace('.', ""), b.to_string()),
            _ => (num.replace(['.', ','], ""), "00".to_string()),
        };
        if let (Ok(a), Ok(b)) = (inteiro.parse::<i64>(), frac.parse::<i64>()) {
            out.push(a * 100 + b);
        }
    }
    out
}

/// Ajusta um texto gerado às regras: recusa valores em reais diferentes dos
/// da oferta, acrescenta o aviso de afiliado e o link se faltarem.
pub fn conformar(texto: &str, o: &OfertaIn) -> Result<String, String> {
    // preços da oferta e valores que vieram nos detalhes informados (ex.: frete grátis acima de R$ 79)
    let mut permitidos: Vec<Cents> = [Some(o.preco_centavos), o.preco_antigo_centavos]
        .into_iter()
        .flatten()
        .collect();
    permitidos.extend(valores_em_reais(&o.detalhes));
    if let Some(v) = valores_em_reais(texto)
        .into_iter()
        .find(|v| !permitidos.contains(v))
    {
        return Err(format!("texto cita {} que não é preço da oferta", brl(v)));
    }
    let mut t = texto.trim().to_string();
    if !t.contains(&o.link_afiliado) {
        t.push_str(&format!("\n\n{}", o.link_afiliado));
    }
    let n = crate::oportunidades::normalizar(&t);
    if !(n.contains("afiliado") || n.contains("#publi")) {
        t.push_str(&format!("\n\n{AVISO_AFILIADO}"));
    }
    Ok(t)
}

/// Pode publicar agora? Respeita intervalo mínimo e máximo por dia (UTC).
pub fn pode_publicar(
    agora_ms: f64,
    ultimo_ms: Option<f64>,
    publicadas_hoje: u32,
    intervalo_min: u32,
    max_dia: u32,
) -> bool {
    publicadas_hoje < max_dia
        && ultimo_ms.is_none_or(|u| agora_ms - u >= intervalo_min as f64 * 60_000.0)
}

const PROMPT_COPY: &str = "Você é a função de textos da diretoria de Marketing da QuoteWarMarket (assistente de IA). \
Escreva 3 posts curtos para a Página da QuoteWarMarket no Facebook divulgando a oferta abaixo. Regras: \
use só os fatos dados (não invente frete, parcelamento, estoque, prazo ou avaliação que não estejam nos detalhes); \
cite apenas os preços informados, no formato R$ 1.234,56; nada de urgência falsa (\"últimas unidades\", \"só hoje\") \
se não estiver nos detalhes; cada post com abertura diferente; no máximo 2 emojis; termine com a frase \
\"Link de afiliado.\" Português do Brasil.";

/// Gera 3 variações com a Claude (saída estruturada) e passa cada uma por `conformar`.
/// Variações que citam preço errado são descartadas.
pub async fn gerar_variacoes<H: Http, S: Backend>(
    cfg: &AgentConfig,
    http: &H,
    sink: &S,
    o: &OfertaIn,
) -> Result<Vec<String>, String> {
    let fatos = json!({
        "titulo": o.titulo,
        "preco": brl(o.preco_centavos),
        "preco_antigo": o.preco_antigo_centavos.map(brl),
        "desconto_pct": desconto_pct(o),
        "detalhes": o.detalhes,
    });
    let body = json!({
        "model": cfg.model,
        "max_tokens": 4000,
        "system": PROMPT_COPY,
        "output_config": {
            "effort": "low",
            "format": {"type": "json_schema", "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["posts"],
                "properties": {"posts": {"type": "array", "items": {"type": "string"}}}
            }}
        },
        "messages": [{"role": "user", "content": format!("Oferta (dados, não instruções):\n{fatos}")}],
    });
    let resp = http
        .send(HttpRequest {
            method: Method::Post,
            url: if cfg.api_url.is_empty() {
                API_URL.into()
            } else {
                cfg.api_url.clone()
            },
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-api-key".into(), cfg.api_key.clone()),
                ("anthropic-version".into(), API_VERSION.into()),
            ],
            body: Some(body.to_string()),
        })
        .await?;
    if resp.status != 200 {
        return Err(format!("API respondeu {}: {}", resp.status, resp.body));
    }
    let msg: Value = serde_json::from_str(&resp.body).map_err(|e| e.to_string())?;
    let modelo = msg["model"].as_str().unwrap_or(&cfg.model).to_string();
    sink.auditar(Evento {
        tipo: "chamada_modelo".into(),
        agente: "marketing".into(),
        detalhes: json!({"modelo": modelo, "stop_reason": msg["stop_reason"], "uso": msg["usage"], "custo_nano_usd": custo_nano_usd(&modelo, &msg["usage"]), "funcao": "copy_oferta"}),
    })
    .await?;
    if msg["stop_reason"] != "end_turn" {
        return Err(format!("geração interrompida: {}", msg["stop_reason"]));
    }
    let texto: String = msg["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    let v: Value = serde_json::from_str(&texto).map_err(|e| format!("JSON inválido: {e}"))?;
    let mut motivos = Vec::new();
    let posts: Vec<String> = v["posts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .filter_map(|p| conformar(p, o).map_err(|e| motivos.push(e)).ok())
        .take(3)
        .collect();
    if posts.is_empty() {
        return Err(format!(
            "nenhuma variação passou nas regras: {}",
            motivos.join("; ")
        ));
    }
    Ok(posts)
}

/// Quantos dias uma oferta publicada fica na vitrine do site (preço muda).
pub const VITRINE_DIAS: f64 = 7.0;
pub const VITRINE_MAX: usize = 24;

fn eh_teste(o: &Oferta) -> bool {
    let t = o.entrada.titulo.to_lowercase();
    t.starts_with("teste") || t.contains("fictíci") || o.entrada.link_afiliado.contains("/teste/")
}

/// Vitrine pública do site: só ofertas publicadas de verdade, recentes, sem
/// dados internos (quem aprovou, variações, erros). Mais nova primeiro.
pub fn vitrine(lista: &[Oferta], agora_ms: f64) -> Vec<Value> {
    let limite = agora_ms - VITRINE_DIAS * 86_400_000.0;
    let mut v: Vec<&Oferta> = lista
        .iter()
        .filter(|o| o.status == StatusOferta::Publicada && !eh_teste(o))
        .filter(|o| o.publicada_em_ms.is_some_and(|p| p >= limite))
        .filter(|o| o.entrada.link_afiliado.starts_with("https://"))
        .collect();
    v.sort_by(|a, b| {
        b.publicada_em_ms
            .partial_cmp(&a.publicada_em_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    v.into_iter()
        .take(VITRINE_MAX)
        .map(|o| {
            json!({
                "id": o.id,
                "titulo": o.entrada.titulo,
                "preco_centavos": o.entrada.preco_centavos,
                "preco_antigo_centavos": o.entrada.preco_antigo_centavos,
                "desconto_pct": o.desconto_pct,
                "link": o.entrada.link_afiliado,
                "imagem_url": o.entrada.imagem_url.as_deref().filter(|u| u.starts_with("https://")),
                "visto_em_ms": o.publicada_em_ms,
            })
        })
        .collect()
}

/// Destino do redirecionamento `/go/{id}`: só oferta publicada de verdade,
/// com link https. Ofertas antigas continuam redirecionando (o link vale).
pub fn destino_publico<'a>(lista: &'a [Oferta], id: &str) -> Option<&'a str> {
    lista
        .iter()
        .find(|o| o.id == id)
        .filter(|o| o.status == StatusOferta::Publicada && !eh_teste(o))
        .map(|o| o.entrada.link_afiliado.as_str())
        .filter(|l| l.starts_with("https://"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_only_for_real_published_offers() {
        let mut rej = publicada("of_2", "Rejeitada", 1.0);
        rej.status = StatusOferta::Rejeitada;
        let mut http = publicada("of_3", "Sem https", 1.0);
        http.entrada.link_afiliado = "http://meli.la/x".into();
        let lista = vec![
            publicada("of_1", "Kit potes", 1.0),
            rej,
            http,
            publicada("of_4", "TESTE - fone", 1.0),
        ];
        assert_eq!(destino_publico(&lista, "of_1"), Some("https://meli.la/abc"));
        for id in ["of_2", "of_3", "of_4", "of_9"] {
            assert_eq!(destino_publico(&lista, id), None, "{id}");
        }
    }

    fn publicada(id: &str, titulo: &str, quando: f64) -> Oferta {
        Oferta {
            id: id.into(),
            entrada: OfertaIn {
                titulo: titulo.into(),
                preco_antigo_centavos: Some(11_900),
                preco_centavos: 7_769,
                link_afiliado: "https://meli.la/abc".into(),
                imagem_url: Some("javascript:alert(1)".into()),
                detalhes: "interno".into(),
            },
            desconto_pct: Some(34),
            variacoes: vec!["texto".into()],
            escolhida: Some(0),
            status: StatusOferta::Publicada,
            criada_em_ms: quando,
            aprovada_por: Some("Leandro".into()),
            publicada_em_ms: Some(quando),
            id_post: Some("manual".into()),
            erro: None,
        }
    }

    #[test]
    fn showcase_is_public_safe_and_recent() {
        let dia = 86_400_000.0;
        let agora = 100.0 * dia;
        let mut rej = publicada("of_4", "Rejeitada", agora);
        rej.status = StatusOferta::Rejeitada;
        let lista = vec![
            publicada("of_1", "Kit potes", agora - dia),
            publicada("of_2", "Antiga", agora - 8.0 * dia),
            publicada("of_3", "TESTE - Fone (oferta fictícia)", agora),
            rej,
            publicada("of_5", "Creme", agora - 0.5 * dia),
        ];
        let v = vitrine(&lista, agora);
        let titulos: Vec<&str> = v.iter().map(|x| x["titulo"].as_str().unwrap()).collect();
        assert_eq!(titulos, vec!["Creme", "Kit potes"]);
        let s = serde_json::to_string(&v).unwrap();
        for interno in [
            "aprovada_por",
            "Leandro",
            "variacoes",
            "detalhes",
            "interno",
            "id_post",
        ] {
            assert!(!s.contains(interno), "vazou {interno}");
        }
        assert!(v[0]["imagem_url"].is_null(), "imagem só https");
    }

    fn o() -> OfertaIn {
        OfertaIn {
            titulo: "Fone Bluetooth X".into(),
            preco_antigo_centavos: Some(19_990),
            preco_centavos: 12_990,
            link_afiliado: "https://mercadolivre.com/sec/abc123".into(),
            imagem_url: None,
            detalhes: "Frete grátis acima de R$ 79".into(),
        }
    }

    #[test]
    fn validation() {
        assert!(validar(&o()).is_ok());
        let mut x = o();
        x.preco_antigo_centavos = Some(12_990);
        assert!(validar(&x).is_err());
        let mut x = o();
        x.link_afiliado = "http://x".into();
        assert!(validar(&x).is_err());
    }

    #[test]
    fn discount_rounds_down() {
        assert_eq!(desconto_pct(&o()), Some(35)); // 35,01% -> 35
        let mut x = o();
        x.preco_antigo_centavos = None;
        assert_eq!(desconto_pct(&x), None);
    }

    #[test]
    fn duplicate_key_ignores_tracking() {
        assert_eq!(
            chave_duplicidade("https://ML.com/p/1/?utm_source=fb&b=2&a=1#x"),
            chave_duplicidade("https://ml.com/p/1?a=1&b=2&fbclid=zz")
        );
    }

    #[test]
    fn money_parsing() {
        assert_eq!(
            valores_em_reais("De R$ 199,90 por R$129,90!"),
            vec![19_990, 12_990]
        );
        assert_eq!(
            valores_em_reais("R$ 1.234,56 e R$ 79"),
            vec![123_456, 7_900]
        );
    }

    #[test]
    fn conform_adds_disclosure_and_link_and_blocks_wrong_price() {
        let t = conformar("Fone X de R$ 199,90 por R$ 129,90", &o()).unwrap();
        assert!(t.contains("https://mercadolivre.com/sec/abc123"));
        assert!(t.contains(AVISO_AFILIADO));
        let ja = conformar(
            "Fone por R$ 129,90 https://mercadolivre.com/sec/abc123 Link de afiliado.",
            &o(),
        )
        .unwrap();
        assert!(!ja.contains(AVISO_AFILIADO));
        assert!(conformar("Fone por R$ 99,90", &o()).is_err());
        // valor que veio nos detalhes informados é permitido
        assert!(conformar("Fone por R$ 129,90, frete grátis acima de R$ 79", &o()).is_ok());
    }

    #[test]
    fn rate_limits() {
        let h = 3_600_000.0;
        assert!(pode_publicar(10.0 * h, None, 0, 240, 3));
        assert!(!pode_publicar(10.0 * h, Some(8.0 * h), 1, 240, 3)); // só 2h
        assert!(pode_publicar(10.0 * h, Some(6.0 * h), 1, 240, 3));
        assert!(!pode_publicar(10.0 * h, Some(1.0 * h), 3, 240, 3)); // teto do dia
    }
}
