//! O nome de um log que muda com o dia, como `app.{data}.log`.

use std::fmt;

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::cabecalho::{calendario, dias};

/// Marca o lugar da data.
pub const DATA: &str = "{data}";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Dia(i64);

impl Dia {
    pub fn novo(ano: u32, mes: u32, dia: u32) -> Option<Self> {
        dias(ano, mes, dia).map(Self)
    }

    /// Pelo relógio deste computador.
    pub fn hoje() -> Self {
        let mut t = Default::default();
        // SAFETY: `t` é escrito inteiro pelo Windows.
        unsafe { GetLocalTime(&mut t) };
        let [ano, mes, dia] = [t.wYear, t.wMonth, t.wDay].map(u32::from);
        Self::novo(ano, mes, dia).unwrap_or(Self(0))
    }

    #[must_use]
    pub fn mais(self, n: i64) -> Self {
        Self(self.0 + n)
    }
}

impl fmt::Display for Dia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (ano, mes, dia) = calendario(self.0);
        write!(f, "{dia:02}/{mes:02}/{ano:04}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ordem {
    AnoMesDia,
    DiaMesAno,
    MesDiaAno,
}

/// Como a data é escrita no nome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Formato {
    ordem: Ordem,
    separador: Option<char>,
}

const SEPARADORES: [char; 3] = ['-', '_', '.'];

impl Formato {
    /// O mais comum, usado se ninguém escolher outro.
    pub const PADRAO: Self = Self {
        ordem: Ordem::AnoMesDia,
        separador: Some('-'),
    };

    /// Na ordem em que são sugeridos: com dia e mês trocáveis, dia primeiro.
    pub fn todos() -> impl Iterator<Item = Self> {
        let com = |ordem| {
            SEPARADORES.map(|s| Self {
                ordem,
                separador: Some(s),
            })
        };
        let junto = Self {
            ordem: Ordem::AnoMesDia,
            separador: None,
        };
        com(Ordem::AnoMesDia)
            .into_iter()
            .chain([junto])
            .chain(com(Ordem::DiaMesAno))
            .chain(com(Ordem::MesDiaAno))
    }

    /// O contrário de `to_string`, como `AAAA-MM-DD`.
    pub fn ler(texto: &str) -> Option<Self> {
        Self::todos().find(|f| f.to_string() == texto)
    }

    fn escrever(self, dia: Dia) -> String {
        let (ano, mes, dia) = calendario(dia.0);
        self.montar(
            &format!("{ano:04}"),
            &format!("{mes:02}"),
            &format!("{dia:02}"),
        )
    }

    fn montar(self, ano: &str, mes: &str, dia: &str) -> String {
        let partes = match self.ordem {
            Ordem::AnoMesDia => [ano, mes, dia],
            Ordem::DiaMesAno => [dia, mes, ano],
            Ordem::MesDiaAno => [mes, dia, ano],
        };
        partes.join(self.separador.map(String::from).as_deref().unwrap_or(""))
    }

    fn tamanho(self) -> usize {
        if self.separador.is_some() { 10 } else { 8 }
    }

    /// O texto inteiro precisa ser uma data que existe.
    fn data(self, texto: &str) -> Option<Dia> {
        if texto.len() != self.tamanho() || !texto.is_ascii() {
            return None;
        }
        let s = usize::from(self.separador.is_some());
        let tamanhos = match self.ordem {
            Ordem::AnoMesDia => [4, 2, 2],
            _ => [2, 2, 4],
        };
        let mut numeros = [0; 3];
        let mut inicio = 0;
        for (n, tamanho) in numeros.iter_mut().zip(tamanhos) {
            if inicio > 0 {
                let entre = &texto[inicio..inicio + s];
                if entre.chars().next() != self.separador {
                    return None;
                }
                inicio += s;
            }
            let parte = &texto[inicio..inicio + tamanho];
            if !parte.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *n = parte.parse().ok()?;
            inicio += tamanho;
        }
        let [a, b, c] = numeros;
        let (ano, mes, dia) = match self.ordem {
            Ordem::AnoMesDia => (a, b, c),
            Ordem::DiaMesAno => (c, b, a),
            Ordem::MesDiaAno => (c, a, b),
        };
        // Fora disto, é mais provável que seja outro número.
        (1990..2100)
            .contains(&ano)
            .then(|| Dia::novo(ano, mes, dia))?
    }
}

impl fmt::Display for Formato {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.montar("AAAA", "MM", "DD"))
    }
}

/// O nome de um arquivo, fixo ou com a data do dia.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Modelo {
    texto: String,
    formato: Option<Formato>,
}

impl Modelo {
    /// O erro é uma mensagem pronta para a tela. `formato` só vale se houver `{data}`.
    pub fn novo(texto: &str, formato: Option<Formato>) -> Result<Self, &'static str> {
        let texto = texto.trim();
        if texto.is_empty() {
            return Err("Escreva o nome do arquivo.");
        }
        let vezes = texto.matches(DATA).count();
        if vezes > 1 {
            return Err("Use {data} só uma vez.");
        }
        let resto = texto.replace(DATA, "");
        let invalido = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
        if resto.contains(invalido) {
            return Err(r#"O nome do arquivo não pode ter \ / : * ? " < > |"#);
        }
        Ok(Self {
            texto: texto.into(),
            formato: (vezes == 1).then(|| formato.unwrap_or(Formato::PADRAO)),
        })
    }

    /// O que este nome pode ser, do mais provável ao menos. O último é sempre o nome fixo.
    pub fn sugerir(nome: &str) -> Vec<Self> {
        let com_data = Self::com_data(nome).into_iter().map(|(m, _)| m);
        let fixo = Self {
            texto: nome.into(),
            formato: None,
        };
        com_data.chain([fixo]).collect()
    }

    /// Cada data que este nome pode ter, da mais provável à menos.
    pub(super) fn com_data(nome: &str) -> Vec<(Self, Dia)> {
        let mut saida = Vec::new();
        let numero = |i: usize| nome.as_bytes().get(i).is_some_and(u8::is_ascii_digit);
        for (i, _) in nome.char_indices().filter(|c| c.1.is_ascii_digit()) {
            if i > 0 && numero(i - 1) {
                continue;
            }
            for formato in Formato::todos() {
                let fim = i + formato.tamanho();
                let data = nome.get(i..fim).and_then(|t| formato.data(t));
                if let Some(dia) = data
                    && !numero(fim)
                {
                    let modelo = Self {
                        texto: format!("{}{DATA}{}", &nome[..i], &nome[fim..]),
                        formato: Some(formato),
                    };
                    saida.push((modelo, dia));
                }
            }
        }
        saida
    }

    pub fn texto(&self) -> &str {
        &self.texto
    }

    /// `None` se o nome é fixo.
    pub fn formato(&self) -> Option<Formato> {
        self.formato
    }

    pub fn nome_em(&self, dia: Dia) -> String {
        match self.formato {
            Some(f) => self.texto.replace(DATA, &f.escrever(dia)),
            None => self.texto.clone(),
        }
    }

    /// O dia deste arquivo, se ele é um dos que o modelo descreve.
    pub fn dia_de(&self, nome: &str) -> Option<Dia> {
        match self.preparar().combina(&nome.to_lowercase())? {
            Combina::Do(dia) => Some(dia),
            Combina::Fixo => None,
        }
    }

    pub(super) fn preparar(&self) -> Preparado {
        let minusculas = self.texto.to_lowercase();
        Preparado(match (self.formato, minusculas.split_once(DATA)) {
            (Some(f), Some((antes, depois))) => Err((antes.into(), f, depois.into())),
            _ => Ok(minusculas),
        })
    }
}

/// Para comparar com muitos nomes.
pub(super) struct Preparado(Result<String, (String, Formato, String)>);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Combina {
    /// O nome fixo.
    Fixo,
    Do(Dia),
}

impl Preparado {
    /// `nome` já em minúsculas. O nome inteiro precisa ser igual.
    pub fn combina(&self, nome: &str) -> Option<Combina> {
        match &self.0 {
            Ok(fixo) => (fixo == nome).then_some(Combina::Fixo),
            Err((antes, f, depois)) => {
                let data = nome.strip_prefix(&**antes)?.strip_suffix(&**depois)?;
                f.data(data).map(Combina::Do)
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use proptest::prelude::*;

    fn dia(a: u32, m: u32, d: u32) -> Dia {
        Dia::novo(a, m, d).unwrap()
    }

    fn acha(modelo: &str, formato: Option<&str>, nome: &str) -> bool {
        let f = formato.map(|f| Formato::ler(f).unwrap());
        let m = Modelo::novo(modelo, f).unwrap();
        m.preparar().combina(&nome.to_lowercase()).is_some()
    }

    #[test]
    fn um_modelo_nao_se_confunde_com_outro_mais_longo() {
        assert!(acha("app.{data}.log", None, "app.2026-01-02.log"));
        assert!(acha("app.{data}.log", None, "APP.2026-01-02.LOG"));
        for outro in [
            "app.agent.2026-01-02.log",
            "app.2026-01-02.log.gz",
            "app.2026-01-02-03.log",
            "app.2026-01-02.1.log",
            "xapp.2026-01-02.log",
            "app.2026-02-30.log",
            "app.20260102.log",
            "app..log",
            "app.{data}.log",
        ] {
            assert!(!acha("app.{data}.log", None, outro), "{outro}");
        }
        assert!(acha(
            "app.agent.{data}.log",
            None,
            "app.agent.2026-01-02.log"
        ));
        assert!(!acha("app.agent.{data}.log", None, "app.2026-01-02.log"));
        assert!(acha("catalina.out", None, "Catalina.out"));
        assert!(!acha("catalina.out", None, "catalina.2026-01-02.out"));
    }

    #[test]
    fn o_nome_de_hoje_segue_o_formato() {
        for (formato, esperado) in [
            ("AAAA-MM-DD", "a.2026-01-02.log"),
            ("AAAAMMDD", "a.20260102.log"),
            ("DD-MM-AAAA", "a.02-01-2026.log"),
            ("AAAA_MM_DD", "a.2026_01_02.log"),
            ("DD.MM.AAAA", "a.02.01.2026.log"),
        ] {
            let m = Modelo::novo("a.{data}.log", Formato::ler(formato)).unwrap();
            assert_eq!(m.nome_em(dia(2026, 1, 2)), esperado);
        }
        let fixo = Modelo::novo("catalina.out", None).unwrap();
        assert_eq!(fixo.nome_em(dia(2026, 1, 2)), "catalina.out");
        assert_eq!(Formato::ler("AAAA/MM/DD"), None);
    }

    #[test]
    fn sugere_o_modelo_a_partir_do_nome() {
        let primeira = |nome: &str| {
            let m = Modelo::sugerir(nome).swap_remove(0);
            (m.texto.clone(), m.formato.map(|f| f.to_string()))
        };
        for (nome, modelo, formato) in [
            (
                "app.agent.2026-01-02.log",
                "app.agent.{data}.log",
                "AAAA-MM-DD",
            ),
            ("app20260102.log", "app{data}.log", "AAAAMMDD"),
            ("app_02-01-2026.log", "app_{data}.log", "DD-MM-AAAA"),
            // Só pode ser mês primeiro.
            ("app.01-31-2026.log", "app.{data}.log", "MM-DD-AAAA"),
            ("ação.2026-01-02", "ação.{data}", "AAAA-MM-DD"),
        ] {
            assert_eq!(primeira(nome), (modelo.into(), Some(formato.into())));
        }
        for fixo in [
            "catalina.out",
            "app.2026-13-02.log",
            "app.120260102.log",
            "app.20260102030405.log",
            "versao-1234-56-78.log",
        ] {
            assert_eq!(primeira(fixo), (fixo.into(), None));
        }
        // Dia e mês trocáveis: as duas leituras, dia primeiro, e o nome fixo por último.
        let todas = Modelo::sugerir("a.02-01-2026.log");
        let formatos: Vec<_> = todas
            .iter()
            .map(|m| m.formato.map(|f| f.to_string()))
            .collect();
        let esperado = [Some("DD-MM-AAAA"), Some("MM-DD-AAAA"), None];
        assert_eq!(formatos, esperado.map(|f| f.map(String::from)));
    }

    #[test]
    fn recusa_nomes_que_o_windows_nao_aceita() {
        for ruim in ["", "  ", "a/b.log", r"..\a.log", "a*.log", "{data}{data}"] {
            assert!(Modelo::novo(ruim, None).is_err(), "{ruim:?}");
        }
    }

    #[test]
    fn dias_seguidos() {
        assert_eq!(dia(2026, 12, 31).mais(1), dia(2027, 1, 1));
        assert_eq!(dia(2026, 1, 2).to_string(), "02/01/2026");
        assert!(Dia::hoje() > dia(2026, 1, 1));
    }

    proptest! {
        #[test]
        fn o_modelo_de_um_nome_devolve_o_nome(
            antes in "[a-zç.]{0,8}", depois in "[a-z.]{0,8}", n in 10_000i64..40_000, f in 0usize..10,
        ) {
            let d = Dia(n);
            let f = Formato::todos().nth(f).unwrap();
            let nome = format!("{antes}{}{depois}", f.escrever(d));
            let sugestoes = Modelo::sugerir(&nome);
            prop_assert!(sugestoes.iter().any(|m| m.formato == Some(f) && m.nome_em(d) == nome));
            for m in &sugestoes {
                let c = m.preparar().combina(&nome.to_lowercase());
                prop_assert!(c.is_some());
                if let Some(Combina::Do(dela)) = c {
                    prop_assert_eq!(m.nome_em(dela), nome.clone());
                }
            }
        }

        #[test]
        fn nenhum_nome_derruba(nome in "\\PC{0,30}") {
            for m in Modelo::sugerir(&nome) {
                let _ = m.preparar().combina(&nome);
                let _ = m.nome_em(Dia::hoje());
            }
        }
    }
}
