//! Painel de metas da operação de afiliados (manual "Cloud IA de Afiliados",
//! caps. 13 e 15). Os números do dia são informados por um humano (o painel
//! do programa de afiliados ainda não está conectado); as contas são feitas
//! aqui, em centavos, nunca pelo modelo.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Meta e premissas. Valem como PROJETADO: quem definiu fica registrado.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Meta em valor de pedidos aprovados atribuídos (não é comissão).
    pub meta_pedidos_centavos: i64,
    /// Taxa média de comissão em pontos-base (8% = 800).
    pub taxa_comissao_bps: i64,
    /// Data inicial e final da meta, AAAA-MM-DD.
    pub inicio: String,
    pub prazo: String,
    pub definida_por: String,
}

/// Fechamento de um dia, informado por um humano.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dia {
    pub data: String,
    pub cliques: i64,
    pub pedidos: i64,
    pub pedidos_aprovados_centavos: i64,
    pub comissao_confirmada_centavos: i64,
    pub cancelamentos: i64,
    pub custo_midia_centavos: i64,
    pub custo_ferramentas_centavos: i64,
    pub custo_producao_centavos: i64,
    pub custo_atendimento_centavos: i64,
    #[serde(default)]
    pub nota: String,
    pub registrado_por: String,
}

/// Dias desde 1970-01-01 para uma data AAAA-MM-DD válida.
pub fn dias_civis(data: &str) -> Option<i64> {
    let p: Vec<&str> = data.split('-').collect();
    if p.len() != 3 || p[0].len() != 4 || p[1].len() != 2 || p[2].len() != 2 {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?);
    let bissexto = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if bissexto => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=max).contains(&d) {
        return None;
    }
    // Algoritmo de Howard Hinnant (days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Data AAAA-MM-DD a partir de dias desde 1970-01-01.
pub fn data_civil(z: i64) -> String {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Data de hoje em Brasília (UTC−3) a partir do relógio em milissegundos.
pub fn hoje_brasilia(agora_ms: f64) -> String {
    let ms = agora_ms as i64 - 3 * 3_600_000;
    data_civil(ms.div_euclid(86_400_000))
}

/// Cliques rastreados pelo site em um dia (rota `/go/{id}`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cliques {
    pub data: String,
    pub total: i64,
    pub por_oferta: std::collections::BTreeMap<String, i64>,
}

/// Robôs de busca e prévias de link não contam como clique.
pub fn eh_robo(user_agent: &str) -> bool {
    let ua = user_agent.to_lowercase();
    ua.is_empty()
        || [
            "bot",
            "crawl",
            "spider",
            "slurp",
            "facebookexternalhit",
            "preview",
            "curl",
            "wget",
            "python",
            "headless",
            "monitor",
        ]
        .iter()
        .any(|m| ua.contains(m))
}

pub fn validar_config(c: &Config) -> Result<(), String> {
    if c.meta_pedidos_centavos < 0 {
        return Err("meta não pode ser negativa".into());
    }
    if !(0..=10_000).contains(&c.taxa_comissao_bps) {
        return Err("taxa_comissao_bps deve estar entre 0 e 10000".into());
    }
    let (Some(i), Some(p)) = (dias_civis(&c.inicio), dias_civis(&c.prazo)) else {
        return Err("datas no formato AAAA-MM-DD".into());
    };
    if p < i {
        return Err("prazo antes do início".into());
    }
    if c.definida_por.trim().is_empty() {
        return Err("informe quem definiu a meta".into());
    }
    Ok(())
}

pub fn validar_dia(d: &Dia) -> Result<(), String> {
    if dias_civis(&d.data).is_none() {
        return Err("data no formato AAAA-MM-DD".into());
    }
    let numeros = [
        d.cliques,
        d.pedidos,
        d.pedidos_aprovados_centavos,
        d.comissao_confirmada_centavos,
        d.cancelamentos,
        d.custo_midia_centavos,
        d.custo_ferramentas_centavos,
        d.custo_producao_centavos,
        d.custo_atendimento_centavos,
    ];
    if numeros.iter().any(|n| *n < 0) {
        return Err("números não podem ser negativos".into());
    }
    if d.registrado_por.trim().is_empty() {
        return Err("informe quem registrou".into());
    }
    if d.nota.len() > 2_000 {
        return Err("nota grande demais".into());
    }
    Ok(())
}

fn custos(d: &Dia) -> i64 {
    d.custo_midia_centavos
        + d.custo_ferramentas_centavos
        + d.custo_producao_centavos
        + d.custo_atendimento_centavos
}

/// Razão em pontos-base (1% = 100), sem divisão por zero.
fn bps(parte: i64, todo: i64) -> Option<i64> {
    (todo > 0).then(|| (parte as i128 * 10_000 / todo as i128) as i64)
}

/// Painel "Hoje / Acumulado / Decisão" do manual, com meta restante e média diária.
pub fn resumo(cfg: Option<&Config>, dias: &[Dia], hoje: &str) -> Value {
    resumo_com_cliques(cfg, dias, &[], hoje)
}

/// Como `resumo`, somando os cliques que o próprio site rastreou.
pub fn resumo_com_cliques(
    cfg: Option<&Config>,
    dias: &[Dia],
    site: &[Cliques],
    hoje: &str,
) -> Value {
    let (ini, fim) = cfg
        .and_then(|c| Some((dias_civis(&c.inicio)?, dias_civis(&c.prazo)?)))
        .unwrap_or((i64::MIN, i64::MAX));
    let no_periodo: Vec<&Dia> = dias
        .iter()
        .filter(|d| dias_civis(&d.data).is_some_and(|x| x >= ini && x <= fim))
        .collect();
    let soma = |f: fn(&Dia) -> i64| no_periodo.iter().map(|d| f(d)).sum::<i64>();
    let cliques = soma(|d| d.cliques);
    let pedidos = soma(|d| d.pedidos);
    let aprovados = soma(|d| d.pedidos_aprovados_centavos);
    let comissao_conf = soma(|d| d.comissao_confirmada_centavos);
    let cancel = soma(|d| d.cancelamentos);
    let custo = no_periodo.iter().map(|d| custos(d)).sum::<i64>();
    let hoje_dia = dias.iter().find(|d| d.data == hoje);

    let meta = cfg.map(|c| {
        let hoje_n = dias_civis(hoje).unwrap_or(ini);
        let restante = (c.meta_pedidos_centavos - aprovados).max(0);
        // Dias restantes contando hoje, se hoje ainda está no período.
        let dias_rest = (fim - hoje_n.max(ini) + 1).max(0);
        let media = (dias_rest > 0).then(|| (restante + dias_rest - 1) / dias_rest);
        json!({
            "meta_pedidos_centavos": c.meta_pedidos_centavos,
            "taxa_comissao_bps": c.taxa_comissao_bps,
            "inicio": c.inicio,
            "prazo": c.prazo,
            "definida_por": c.definida_por,
            "comissao_estimada_da_meta_centavos": (c.meta_pedidos_centavos as i128 * c.taxa_comissao_bps as i128 / 10_000) as i64,
            "comissao_estimada_acumulada_centavos": (aprovados as i128 * c.taxa_comissao_bps as i128 / 10_000) as i64,
            "meta_restante_centavos": restante,
            "dias_restantes": dias_rest,
            "media_diaria_necessaria_centavos": media,
            "progresso_bps": bps(aprovados, c.meta_pedidos_centavos),
        })
    });

    let rastreados: i64 = site
        .iter()
        .filter(|c| dias_civis(&c.data).is_some_and(|x| x >= ini && x <= fim))
        .map(|c| c.total)
        .sum();
    let rastreados_hoje = site.iter().find(|c| c.data == hoje).map_or(0, |c| c.total);

    json!({
        "hoje": hoje,
        "hoje_registrado": hoje_dia,
        "cliques_site": {"acumulado": rastreados, "hoje": rastreados_hoje},
        "acumulado": {
            "dias_registrados": no_periodo.len(),
            "cliques": cliques,
            "pedidos": pedidos,
            "pedidos_aprovados_centavos": aprovados,
            "comissao_confirmada_centavos": comissao_conf,
            "cancelamentos": cancel,
            "custos_centavos": custo,
            "resultado_liquido_centavos": comissao_conf - custo,
            "conversao_bps": bps(pedidos, cliques),
            "cancelamento_bps": bps(cancel, pedidos),
            "ticket_medio_centavos": (pedidos > 0).then(|| aprovados / pedidos),
        },
        "meta": meta,
        "regras": "Pedidos aprovados são do lojista; receita da empresa é só a comissão confirmada pelo programa. Comissão estimada = pedidos aprovados × taxa (ESTIMADO). Meta = PROJETADO por quem a definiu.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dia(data: &str, aprovados: i64, pedidos: i64, cliques: i64) -> Dia {
        Dia {
            data: data.into(),
            cliques,
            pedidos,
            pedidos_aprovados_centavos: aprovados,
            comissao_confirmada_centavos: aprovados * 8 / 100,
            cancelamentos: 1,
            custo_midia_centavos: 1_000,
            custo_ferramentas_centavos: 0,
            custo_producao_centavos: 0,
            custo_atendimento_centavos: 0,
            nota: String::new(),
            registrado_por: "Leandro".into(),
        }
    }

    fn cfg() -> Config {
        Config {
            meta_pedidos_centavos: 8_500_000,
            taxa_comissao_bps: 800,
            inicio: "2026-11-28".into(),
            prazo: "2026-12-31".into(),
            definida_por: "Leandro".into(),
        }
    }

    #[test]
    fn civil_dates_roundtrip() {
        assert_eq!(dias_civis("1970-01-01"), Some(0));
        assert_eq!(
            dias_civis("2026-12-31").unwrap() - dias_civis("2026-11-28").unwrap(),
            33
        );
        assert_eq!(data_civil(dias_civis("2028-02-29").unwrap()), "2028-02-29");
        assert!(dias_civis("2026-02-29").is_none());
        assert!(dias_civis("2026-13-01").is_none());
        assert!(dias_civis("26-1-1").is_none());
        // 28/11/2026 00:30 em Brasília = 03:30 UTC.
        let ms =
            (dias_civis("2026-11-28").unwrap() * 86_400_000 + 3 * 3_600_000 + 1_800_000) as f64;
        assert_eq!(hoje_brasilia(ms), "2026-11-28");
        assert_eq!(hoje_brasilia(ms - 3_600_000.0), "2026-11-27");
    }

    #[test]
    fn summary_matches_manual() {
        let c = cfg();
        let r = resumo(Some(&c), &[], "2026-11-28");
        // 34 dias contando 28/11 e 31/12; R$ 85.000 ÷ 34 = R$ 2.500,00.
        assert_eq!(r["meta"]["dias_restantes"], 34);
        assert_eq!(r["meta"]["media_diaria_necessaria_centavos"], 250_000);
        assert_eq!(r["meta"]["comissao_estimada_da_meta_centavos"], 680_000);

        let dias = vec![
            dia("2026-11-28", 100_000, 4, 200),
            dia("2026-11-29", 50_000, 2, 100),
            dia("2026-11-20", 999_999, 9, 9),
        ];
        let r = resumo(Some(&c), &dias, "2026-11-29");
        let a = &r["acumulado"];
        assert_eq!(a["dias_registrados"], 2, "fora do período não conta");
        assert_eq!(a["pedidos_aprovados_centavos"], 150_000);
        assert_eq!(a["conversao_bps"], 200); // 6 / 300 = 2%
        assert_eq!(a["cancelamento_bps"], 3_333);
        assert_eq!(a["resultado_liquido_centavos"], 12_000 - 2_000);
        assert_eq!(a["ticket_medio_centavos"], 25_000);
        assert_eq!(r["meta"]["meta_restante_centavos"], 8_350_000);
        assert_eq!(r["meta"]["dias_restantes"], 33);
        assert_eq!(r["meta"]["media_diaria_necessaria_centavos"], 253_031); // para cima
        assert_eq!(r["hoje_registrado"]["data"], "2026-11-29");
    }

    #[test]
    fn no_config_and_after_deadline() {
        let r = resumo(None, &[dia("2026-11-28", 1, 0, 0)], "2026-11-28");
        assert!(r["meta"].is_null());
        assert!(r["acumulado"]["conversao_bps"].is_null());
        let r = resumo(Some(&cfg()), &[], "2027-01-05");
        assert_eq!(r["meta"]["dias_restantes"], 0);
        assert!(r["meta"]["media_diaria_necessaria_centavos"].is_null());
    }

    #[test]
    fn site_clicks_and_bots() {
        let c = vec![
            Cliques {
                data: "2026-11-28".into(),
                total: 5,
                ..Default::default()
            },
            Cliques {
                data: "2026-11-29".into(),
                total: 2,
                ..Default::default()
            },
            Cliques {
                data: "2026-11-01".into(),
                total: 99,
                ..Default::default()
            },
        ];
        let r = resumo_com_cliques(Some(&cfg()), &[], &c, "2026-11-29");
        assert_eq!(r["cliques_site"]["acumulado"], 7);
        assert_eq!(r["cliques_site"]["hoje"], 2);
        assert!(eh_robo("facebookexternalhit/1.1"));
        assert!(eh_robo("Googlebot/2.1"));
        assert!(eh_robo(""));
        assert!(!eh_robo(
            "Mozilla/5.0 (Linux; Android 14) Chrome/131 Mobile Safari/537.36"
        ));
    }

    #[test]
    fn validation() {
        assert!(validar_config(&cfg()).is_ok());
        let mut c = cfg();
        c.prazo = "2026-11-01".into();
        assert!(validar_config(&c).is_err());
        let mut d = dia("2026-11-28", 1, 1, 1);
        assert!(validar_dia(&d).is_ok());
        d.cliques = -1;
        assert!(validar_dia(&d).is_err());
        let mut d = dia("2026-11-28", 1, 1, 1);
        d.registrado_por = " ".into();
        assert!(validar_dia(&d).is_err());
    }
}
