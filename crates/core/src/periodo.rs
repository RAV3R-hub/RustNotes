//! A data e a hora que alguém escreve para limitar um período.

use crate::cabecalho::{ano_inteiro, calendario, dias};

const DIA: i64 = 86_400_000;
const NAO_ENTENDI: &str = "Não entendi a data. Exemplos: 10:14, 1014, 02/01/2026 10:14:03.";

/// Até onde alguém escreveu. O que falta vale por inteiro: `10:15` é o minuto todo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Precisao {
    Dia,
    Minuto,
    Segundo,
    /// Uma, duas ou três casas.
    Fracao(u32),
}

/// Uma data e hora, com a duração do que foi escrito.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Momento {
    /// Sem dia, conta desde a meia-noite.
    inicio: i64,
    sem_dia: bool,
    precisao: Precisao,
}

impl Momento {
    /// O erro é uma mensagem pronta para a tela.
    pub fn ler(texto: &str) -> Result<Self, String> {
        ler(texto.trim()).map_err(|e| match e {
            Erro::NaoEntendi => NAO_ENTENDI.to_owned(),
            Erro::HoraImpossivel(h) => {
                format!("A hora {h} não existe. O dia vai de 00:00 a 23:59:59.")
            }
        })
    }

    /// Um instante exato, como os das linhas do log.
    pub fn exato(instante: i64) -> Self {
        Self {
            inicio: instante,
            sem_dia: false,
            precisao: Precisao::Fracao(3),
        }
    }

    /// O segundo inteiro em que `instante` está.
    pub fn no_segundo(instante: i64) -> Self {
        Self {
            inicio: instante.div_euclid(1000) * 1000,
            sem_dia: false,
            precisao: Precisao::Segundo,
        }
    }

    pub fn no_minuto(instante: i64) -> Self {
        Self {
            inicio: instante.div_euclid(60_000) * 60_000,
            sem_dia: false,
            precisao: Precisao::Minuto,
        }
    }

    pub fn sem_dia(&self) -> bool {
        self.sem_dia
    }

    /// Completa uma hora sem dia com o dia de `instante`.
    pub fn no_dia_de(self, instante: i64) -> Self {
        if !self.sem_dia {
            return self;
        }
        Self {
            inicio: instante.div_euclid(DIA) * DIA + self.inicio,
            sem_dia: false,
            ..self
        }
    }

    pub fn no_dia_seguinte(self) -> Self {
        Self {
            inicio: self.inicio + DIA,
            ..self
        }
    }

    pub fn inicio(&self) -> i64 {
        self.inicio
    }

    /// O último milissegundo do que foi escrito.
    pub fn fim(&self) -> i64 {
        let duracao = match self.precisao {
            Precisao::Dia => DIA,
            Precisao::Minuto => 60_000,
            Precisao::Segundo => 1000,
            Precisao::Fracao(casas) => 1000 / 10i64.pow(casas),
        };
        self.inicio + duracao - 1
    }

    /// Como `02/01/2026 10:14:03,5`, sem inventar precisão.
    pub fn texto(&self) -> String {
        let (ano, mes, dia) = calendario(self.inicio.div_euclid(DIA));
        let ms = self.inicio.rem_euclid(DIA);
        let data = format!("{dia:02}/{mes:02}/{ano:04}");
        let hora = format!("{:02}:{:02}", ms / 3_600_000, ms / 60_000 % 60);
        let segundos = ms / 1000 % 60;
        match self.precisao {
            Precisao::Dia => data,
            Precisao::Minuto => format!("{data} {hora}"),
            Precisao::Segundo => format!("{data} {hora}:{segundos:02}"),
            Precisao::Fracao(casas) => {
                let fracao = format!("{:03}", ms % 1000);
                let fracao = &fracao[..casas as usize];
                format!("{data} {hora}:{segundos:02},{fracao}")
            }
        }
    }
}

enum Erro {
    NaoEntendi,
    /// Tem a forma de uma hora, como `25:60`.
    HoraImpossivel(String),
}

/// `1014` vira `10:14`, e `101403,5` vira `10:14:03,5`. `None` se não tem essa forma.
fn com_dois_pontos(t: &str) -> Option<String> {
    let (inteira, fracao) = t.split_at(t.find([',', '.']).unwrap_or(t.len()));
    if !inteira.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match inteira.len() {
        4 if fracao.is_empty() => Some(format!("{}:{}", &t[..2], &t[2..])),
        6 => Some(format!("{}:{}:{}", &t[..2], &t[2..4], &t[4..])),
        _ => None,
    }
}

/// Se só os valores estão errados.
fn parece_hora(t: &str) -> bool {
    let (inteira, fracao) = t.split_once([',', '.']).unwrap_or((t, "0"));
    if fracao.is_empty() || !fracao.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let partes: Vec<&str> = inteira.split(':').collect();
    let dois = |p: &&str| p.len() <= 2 && numero(p).is_some();
    (2..=3).contains(&partes.len()) && partes.iter().all(dois)
}

fn numero(t: &str) -> Option<u32> {
    let so_digitos = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    t.parse().ok().filter(|_| so_digitos && t.len() <= 4)
}

fn tres(t: &str, sinal: char) -> Option<[&str; 3]> {
    let mut p = t.split(sinal);
    let r = [p.next()?, p.next()?, p.next()?];
    p.next().is_none().then_some(r)
}

fn ano(t: &str) -> Option<u32> {
    match t.len() {
        2 => numero(t).map(ano_inteiro),
        4 => numero(t),
        _ => None,
    }
}

fn ler_dia(t: &str, ano_primeiro: bool) -> Option<i64> {
    let (a, m, d) = if t.contains('-') {
        let [a, m, d] = tres(t, '-')?;
        (a, m, d)
    } else if ano_primeiro {
        let [a, m, d] = tres(t, '/')?;
        (a, m, d)
    } else {
        let [d, m, a] = tres(t, '/')?;
        (a, m, d)
    };
    dias(ano(a)?, numero(m)?, numero(d)?)
}

/// `HH:MM`, `HH:MM:SS` ou com fração. Devolve os milissegundos.
fn ler_hora(t: &str) -> Option<(i64, Precisao)> {
    let mut partes = t.splitn(3, ':');
    let hora = numero(partes.next()?).filter(|h| *h < 24)?;
    let minuto = numero(partes.next()?).filter(|m| *m < 60)?;
    let minutos = i64::from(hora * 60 + minuto) * 60_000;
    let Some(resto) = partes.next() else {
        return Some((minutos, Precisao::Minuto));
    };
    let (segundo, fracao) = match resto.split_once([',', '.']) {
        Some((s, f)) => (s, Some(f)),
        None => (resto, None),
    };
    let segundos = minutos + i64::from(numero(segundo).filter(|s| *s < 60)?) * 1000;
    let Some(fracao) = fracao else {
        return Some((segundos, Precisao::Segundo));
    };
    if fracao.is_empty() || !fracao.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // O log é comparado em milissegundos.
    let casas = fracao.len().min(3);
    let valor: i64 = fracao[..casas].parse().ok()?;
    let ms = valor * 10i64.pow(3 - casas as u32);
    Some((segundos + ms, Precisao::Fracao(casas as u32)))
}

/// Tira o fuso do fim de uma data colada do log: a comparação usa a hora escrita.
fn sem_fuso(t: &str) -> &str {
    if let Some(t) = t.strip_suffix(['Z', 'z']) {
        return t;
    }
    let Some(i) = t.rfind(['+', '-']) else {
        return t;
    };
    let fuso = t[i + 1..].replace(':', "");
    // Só depois da hora: em `2026-01-02`, o sinal é da data.
    if fuso.len() == 4 && numero(&fuso).is_some() && t[..i].contains(':') {
        &t[..i]
    } else {
        t
    }
}

fn ler(texto: &str) -> Result<Momento, Erro> {
    let t = texto.strip_prefix('[').unwrap_or(texto);
    let t = sem_fuso(t.strip_suffix(']').unwrap_or(t));
    let (dia, hora, ano_primeiro) = if let Some((d, h)) = t.split_once('@') {
        (Some(d), Some(h), true)
    } else if let Some((d, h)) = t.split_once([' ', 'T']) {
        (Some(d), Some(h.trim()), false)
    } else if t.contains(':') || com_dois_pontos(t).is_some() {
        (None, Some(t), false)
    } else {
        (Some(t), None, false)
    };
    let dias = match dia {
        Some(d) => ler_dia(d, ano_primeiro).ok_or(Erro::NaoEntendi)?,
        None => 0,
    };
    let (ms, precisao) = match hora {
        Some(h) => {
            let inteira = com_dois_pontos(h);
            let inteira = inteira.as_deref().unwrap_or(h);
            ler_hora(inteira).ok_or_else(|| {
                if parece_hora(inteira) {
                    Erro::HoraImpossivel(h.to_owned())
                } else {
                    Erro::NaoEntendi
                }
            })?
        }
        None => (0, Precisao::Dia),
    };
    Ok(Momento {
        inicio: dias * DIA + ms,
        sem_dia: dia.is_none(),
        precisao,
    })
}

#[cfg(test)]
mod testes {
    use super::*;
    use proptest::prelude::*;

    fn certo(t: &str) -> String {
        Momento::ler(t).unwrap_or_else(|_| panic!("{t}")).texto()
    }

    #[test]
    fn entende_o_que_se_escreve_e_o_que_se_cola() {
        for (t, esperado) in [
            ("02/01/2026 10:14", "02/01/2026 10:14"),
            (" 2/1/2026  10:14:03 ", "02/01/2026 10:14:03"),
            ("02/01/26 10:14:03,5", "02/01/2026 10:14:03,5"),
            ("2026-01-02 10:14", "02/01/2026 10:14"),
            ("2026-01-02T10:14:03.678-0300", "02/01/2026 10:14:03,678"),
            ("2026-01-02T10:14:03+05:30", "02/01/2026 10:14:03"),
            ("2026-01-02T10:14:03.678901Z", "02/01/2026 10:14:03,678"),
            ("[26/01/02@10:14:03.678-0300]", "02/01/2026 10:14:03,678"),
            ("[2026/01/02@10:14:03.678-0300]", "02/01/2026 10:14:03,678"),
            ("02/01/2026", "02/01/2026"),
            ("2026-01-02", "02/01/2026"),
            ("02/01/2026 1014", "02/01/2026 10:14"),
            ("2/1/26  101403", "02/01/2026 10:14:03"),
            ("2026-01-02 1014", "02/01/2026 10:14"),
            ("2026-01-02T101403,5", "02/01/2026 10:14:03,5"),
            // Quatro algarismos depois da data são a hora, mesmo parecendo um ano.
            ("02/01/2026 2026", "02/01/2026 20:26"),
        ] {
            assert_eq!(certo(t), esperado, "{t}");
        }
        for t in [
            "",
            "ontem",
            "10",
            "10:",
            "24:00",
            "10:60",
            "10:14:60",
            "10:14:03,",
            "10:14:03,x",
            "31/02/2026 10:14",
            "2026-13-01",
            "1/2",
            "02/01/2026 10",
            "02/01/2026 x",
            "+",
            "[",
            "T",
            "02/01/2026 10:14 x",
            "ç:ç",
            "101",
            "10140",
            "1014033",
            "02/01/2026 101",
            "1014,5",
            "10h14",
        ] {
            assert!(Momento::ler(t).is_err(), "{t}");
        }
    }

    #[test]
    fn o_que_falta_vale_por_inteiro() {
        let duracao = |t: &str| {
            let m = Momento::ler(t).unwrap();
            m.fim() - m.inicio() + 1
        };
        assert_eq!(duracao("10:15"), 60_000);
        assert_eq!(duracao("10:15:03"), 1000);
        assert_eq!(duracao("10:15:03,5"), 100);
        assert_eq!(duracao("10:15:03,57"), 10);
        assert_eq!(duracao("10:15:03,578"), 1);
        assert_eq!(duracao("02/01/2026"), DIA);
    }

    #[test]
    fn hora_sem_os_dois_pontos() {
        for (t, igual) in [
            ("1014", "10:14"),
            ("0000", "00:00"),
            ("2359", "23:59"),
            // Um ano sozinho não é uma data: vale como hora, e o campo mostra o que entendeu.
            ("2026", "20:26"),
            ("101403", "10:14:03"),
            ("101403,25", "10:14:03,25"),
        ] {
            assert_eq!(Momento::ler(t), Momento::ler(igual), "{t}");
            assert!(Momento::ler(t).unwrap().sem_dia());
        }
    }

    #[test]
    fn hora_impossivel_diz_qual() {
        for (t, hora) in [
            ("2560", "2560"),
            ("1060", "1060"),
            ("101475", "101475"),
            ("24:00", "24:00"),
            ("02/01/2026 2560", "2560"),
            ("02/01/2026 10:99", "10:99"),
        ] {
            let e = Momento::ler(t).unwrap_err();
            assert!(
                e.starts_with(&format!("A hora {hora} não existe.")),
                "{t}: {e}"
            );
        }
        for t in ["31/02/2026 1014", "31/02/2026 2560", "10143", "agora"] {
            assert_eq!(Momento::ler(t).unwrap_err(), NAO_ENTENDI, "{t}");
        }
    }

    #[test]
    fn hora_sem_dia() {
        let m = Momento::ler("10:14").unwrap();
        assert!(m.sem_dia());
        let base = Momento::ler("02/01/2026 23:59").unwrap();
        assert!(!base.sem_dia());
        let m = m.no_dia_de(base.inicio());
        assert_eq!(
            (m.texto().as_str(), m.sem_dia()),
            ("02/01/2026 10:14", false)
        );
        assert_eq!(m.no_dia_seguinte().texto(), "03/01/2026 10:14");
        assert_eq!(base.no_dia_de(0), base);
        assert_eq!(
            Momento::exato(base.inicio()).texto(),
            "02/01/2026 23:59:00,000"
        );
    }

    proptest! {
        #[test]
        fn o_texto_volta_a_ser_o_mesmo(ms in 0i64..4_000_000_000_000) {
            let m = Momento::exato(ms);
            prop_assert_eq!(Momento::ler(&m.texto()).unwrap(), m);
        }

        #[test]
        fn texto_qualquer_nao_quebra(t in "[0-9:/T@,.\\[\\]+Zç -]{0,30}") {
            let _ = Momento::ler(&t).map(|m| m.texto());
        }
    }
}
