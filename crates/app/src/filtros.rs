//! O que cada filtro em uso pede: o período e os campos escritos por alguém e como resumi-los.

use rustnotes_core::criterio::Campos;
use rustnotes_core::periodo::Momento;

const SEM_DATAS: &str = "Não reconheci data e hora neste arquivo.";

/// Um filtro em uso, como aparece no selo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmUso {
    pub curto: String,
    pub inteiro: String,
}

/// O período em uso. Um lado vazio fica em aberto.
#[derive(Default)]
pub struct Periodo {
    pub de: Option<Momento>,
    pub ate: Option<Momento>,
    /// O último período pedido é inválido; o anterior continua valendo.
    pub erro: Option<String>,
    /// Muda quando alguém aplica um período: os campos passam a mostrar as datas completas.
    pub revisao: u64,
}

impl Periodo {
    pub fn vazio(&self) -> bool {
        self.de.is_none() && self.ate.is_none()
    }

    /// `dia` é um instante do dia que completa uma hora sem data; `None` se o arquivo não tem
    /// datas. Devolve `true` se o período mudou.
    pub fn escrever(&mut self, de: &str, ate: &str, dia: Option<i64>) -> bool {
        match ler(de, ate, dia) {
            Ok((de, ate)) => self.trocar(de, ate),
            Err(e) => {
                self.erro = Some(e);
                false
            }
        }
    }

    /// Devolve `true` se o período mudou.
    pub fn trocar(&mut self, de: Option<Momento>, ate: Option<Momento>) -> bool {
        if invertido(de, ate) {
            self.erro = Some("O início vem depois do fim.".into());
            return false;
        }
        self.erro = None;
        self.revisao += 1;
        let mudou = (self.de, self.ate) != (de, ate);
        (self.de, self.ate) = (de, ate);
        mudou
    }

    pub fn textos(&self) -> [String; 2] {
        [self.de, self.ate].map(|m| m.map_or_else(String::new, |m| m.texto()))
    }

    pub fn em_uso(&self) -> Option<EmUso> {
        if self.vazio() {
            return None;
        }
        let [de, ate] = self.textos();
        let curto = |t: &str, aberto: &str| match t.split_once(' ') {
            // Sem os milissegundos, que continuam no texto inteiro.
            Some((_, hora)) => hora.split(',').next().unwrap_or(hora).to_owned(),
            None if t.is_empty() => aberto.to_owned(),
            None => t.to_owned(),
        };
        let inteiro = match (de.as_str(), ate.as_str()) {
            (de, "") => format!("Período: a partir de {de}"),
            ("", ate) => format!("Período: até {ate}"),
            (de, ate) => format!("Período: de {de} até {ate}"),
        };
        Some(EmUso {
            curto: format!("{} → {}", curto(&de, "início"), curto(&ate, "fim")),
            inteiro,
        })
    }
}

/// Na ordem em que aparecem no log.
pub const NOMES_DOS_CAMPOS: [&str; 3] = ["PID", "Thread", "Sessão"];

/// PID, thread e sessão em uso.
#[derive(Default)]
pub struct CamposEmUso {
    pub campos: Campos,
    pub textos: [String; 3],
    /// Os últimos valores pedidos são inválidos; os anteriores continuam valendo.
    pub erro: Option<String>,
    /// Muda quando alguém aplica os campos.
    pub revisao: u64,
}

impl CamposEmUso {
    /// Devolve `true` se os campos mudaram.
    pub fn escrever(&mut self, textos: [String; 3]) -> bool {
        let textos = textos.map(|t| t.trim().to_owned());
        let [pid, thread, sessao] = &textos;
        match Campos::ler(pid, thread, sessao) {
            Ok(campos) => {
                let mudou = campos != self.campos;
                self.erro = None;
                self.revisao += 1;
                (self.campos, self.textos) = (campos, textos);
                mudou
            }
            Err(e) => {
                self.erro = Some(e);
                false
            }
        }
    }

    /// Troca só um dos campos.
    pub fn trocar(&mut self, qual: usize, valor: String) -> bool {
        let mut textos = self.textos.clone();
        textos[qual] = valor;
        self.escrever(textos)
    }

    pub fn em_uso(&self) -> Vec<EmUso> {
        let resumir = |(nome, texto): (&str, &String)| {
            let valores = texto.split(',').map(str::trim).filter(|v| !v.is_empty());
            let valores: Vec<&str> = valores.collect();
            (!valores.is_empty()).then(|| EmUso {
                curto: format!("{nome} {}", valores.join(", ")),
                inteiro: format!("{nome}: {}", valores.join(" ou ")),
            })
        };
        let campos = NOMES_DOS_CAMPOS.into_iter().zip(&self.textos);
        campos.filter_map(resumir).collect()
    }
}

/// Dia, hora e minuto, que bastam para saber onde procurar.
pub fn ate_o_minuto(instante: i64) -> String {
    Momento::no_minuto(instante).texto()
}

fn invertido(de: Option<Momento>, ate: Option<Momento>) -> bool {
    de.zip(ate).is_some_and(|(d, a)| d.inicio() > a.fim())
}

type Extremos = (Option<Momento>, Option<Momento>);

fn ler(de: &str, ate: &str, dia: Option<i64>) -> Result<Extremos, String> {
    let ler = |t: &str| {
        let t = t.trim();
        (!t.is_empty()).then(|| Momento::ler(t)).transpose()
    };
    let (mut de, mut ate) = (ler(de)?, ler(ate)?);
    if de.is_none() && ate.is_none() {
        return Ok((None, None));
    }
    let dia = dia.ok_or(SEM_DATAS)?;
    de = de.map(|d| d.no_dia_de(dia));
    if let Some(a) = ate.filter(Momento::sem_dia) {
        let a = a.no_dia_de(de.map_or(dia, |d| d.inicio()));
        // `23:50` até `00:10` atravessa a meia-noite.
        let vira = invertido(de, Some(a));
        ate = Some(if vira { a.no_dia_seguinte() } else { a });
    }
    Ok((de, ate))
}

#[cfg(test)]
mod testes {
    use super::*;

    fn dia() -> Option<i64> {
        Some(Momento::ler("02/01/2026 08:00").unwrap().inicio())
    }

    #[test]
    fn completa_o_dia() {
        let mut p = Periodo::default();
        assert!(p.escrever("10:14", " 10:15 ", dia()));
        assert_eq!(p.textos(), ["02/01/2026 10:14", "02/01/2026 10:15"]);
        let em_uso = p.em_uso().unwrap();
        assert_eq!(em_uso.curto, "10:14 → 10:15");
        assert_eq!(
            em_uso.inteiro,
            "Período: de 02/01/2026 10:14 até 02/01/2026 10:15"
        );
        // O fim segue o dia do início, e não o da tela.
        assert!(p.escrever("05/01/2026 23:50", "00:10", dia()));
        assert_eq!(p.textos(), ["05/01/2026 23:50", "06/01/2026 00:10"]);
        // O mesmo minuto vale por inteiro.
        assert!(p.escrever("10:14:30", "10:14", dia()));
        assert_eq!(p.textos()[1], "02/01/2026 10:14");
        assert!(p.escrever("", "10:14", dia()));
        assert_eq!(p.em_uso().unwrap().curto, "início → 10:14");
        assert!(p.escrever("10:14:03,25", "", dia()));
        assert_eq!(p.em_uso().unwrap().curto, "10:14:03 → fim");
        assert!(p.em_uso().unwrap().inteiro.contains("10:14:03,25"));
        assert!(p.escrever("", "", None));
        assert_eq!(p.em_uso(), None);
    }

    #[test]
    fn campos_em_uso() {
        let mut c = CamposEmUso::default();
        assert!(c.escrever(["".into(), " 7,, 8 ".into(), "as-6".into()]));
        let em_uso = c.em_uso();
        assert_eq!(em_uso[0].curto, "Thread 7, 8");
        assert_eq!(em_uso[0].inteiro, "Thread: 7 ou 8");
        assert_eq!(em_uso[1].curto, "Sessão as-6");
        assert!(!c.trocar(2, "AS-6".into()), "é a mesma sessão");
        assert!(!c.trocar(0, "x".into()));
        assert!(c.erro.is_some() && c.em_uso().len() == 2);
        assert!(c.trocar(0, "1".into()) && c.erro.is_none());
        assert!(c.escrever(Default::default()) && c.em_uso().is_empty());
    }

    #[test]
    fn um_erro_mantem_o_periodo_anterior() {
        let mut p = Periodo::default();
        p.escrever("10:14", "", dia());
        let revisao = p.revisao;
        assert!(!p.escrever("03/01/2026 10:00", "02/01/2026 10:00", dia()));
        assert_eq!(p.erro.as_deref(), Some("O início vem depois do fim."));
        assert!(!p.escrever("agora", "", dia()));
        assert!(p.erro.as_deref().unwrap().starts_with("Não entendi"));
        assert!(!p.escrever("10:15", "", None));
        assert_eq!(p.erro.as_deref(), Some(SEM_DATAS));
        assert_eq!(p.textos()[0], "02/01/2026 10:14");
        assert_eq!(p.revisao, revisao, "o que foi digitado continua no campo");
        // Repetir o mesmo não refaz o filtro, mas completa o campo.
        assert!(!p.escrever("10:14", "", dia()));
        assert!(p.erro.is_none() && p.revisao > revisao);
    }
}
