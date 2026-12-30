//! O começo de cada linha de um log: data e hora, PID, thread e sessão.

use std::borrow::Cow;

use crate::encoding::{TextEncoding, newline_ends};

/// O cabeçalho precisa caber nos primeiros caracteres da linha.
const LIMITE: usize = 1 << 10;
/// Quantas linhas precisam ser reconhecidas para valer um formato.
const LINHAS_NECESSARIAS: usize = 2;
const DIA: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Formato {
    /// `2026-01-02T03:04:05.678-0300`, com `T` ou espaço, fração e fuso opcionais.
    Iso,
    /// `[26/01/02@03:04:05.678-0300]`, com dois ou quatro dígitos no ano.
    Colchetes,
}

/// O que um arquivo permite filtrar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reconhecido {
    pub data: Option<Formato>,
    /// As linhas têm PID, thread e sessão.
    pub campos: bool,
}

/// A data e a hora como estão escritas, em milissegundos desde 1970. O fuso não é aplicado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Data {
    pub instante: i64,
    /// Em minutos.
    pub fuso: Option<i16>,
}

/// O que o cabeçalho de uma linha diz.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cabecalho {
    /// Em milissegundos, como em `Data`.
    pub instante: i64,
    /// PID, thread e sessão, se o cabeçalho tem essas colunas.
    pub campos: Option<[String; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colunas<'a> {
    pub pid: &'a [u8],
    pub thread: &'a [u8],
    pub sessao: &'a [u8],
}

/// O começo de uma linha, em UTF-8 ou em bytes compatíveis com ASCII.
pub struct Comeco<'a> {
    texto: Cow<'a, [u8]>,
    /// A linha continua depois disto.
    cortado: bool,
}

impl<'a> Comeco<'a> {
    pub fn novo(linha: &'a [u8], enc: TextEncoding) -> Self {
        let limite = if enc.is_utf16() { 2 * LIMITE } else { LIMITE };
        let cortado = linha.len() > limite;
        let linha = &linha[..linha.len().min(limite)];
        let texto = match enc {
            TextEncoding::Utf8 => Cow::Borrowed(linha),
            TextEncoding::Windows1252 if linha.is_ascii() => Cow::Borrowed(linha),
            _ => match enc.decodificar(linha) {
                Cow::Borrowed(t) => Cow::Borrowed(t.as_bytes()),
                Cow::Owned(t) => Cow::Owned(t.into_bytes()),
            },
        };
        Self { texto, cortado }
    }

    /// A data e onde ela termina.
    pub fn data(&self, formato: Formato) -> Option<(Data, usize)> {
        ler_data(&self.texto, formato)
    }

    /// As colunas depois da data. A 4ª, o nível, também precisa ser um número.
    pub fn colunas(&self, fim_da_data: usize) -> Option<Colunas<'_>> {
        let resto = &self.texto[fim_da_data..];
        if !resto.first().is_some_and(|b| espaco(*b)) {
            return None;
        }
        let mut partes = resto.split(|b| espaco(*b)).filter(|p| !p.is_empty());
        let mut numero = || partes.next().filter(|p| p.iter().all(u8::is_ascii_digit));
        let (pid, thread, _) = (numero()?, numero()?, numero()?);
        let sessao = partes.next()?;
        // Cortada, a coluna poderia parecer outra.
        if self.cortado && partes.next().is_none() {
            return None;
        }
        Some(Colunas {
            pid,
            thread,
            sessao,
        })
    }
}

fn espaco(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// O formato que reconhece mais linhas de `amostra`, que é o começo do texto.
pub fn reconhecer(amostra: &[u8], enc: TextEncoding) -> Reconhecido {
    let mut iso = 0;
    let mut colchetes = 0;
    let mut campos = 0;
    let mut inicio = 0;
    let fins = newline_ends(amostra, 0, enc).map(|q| q as usize);
    for fim in fins.chain([amostra.len()]) {
        let comeco = Comeco::novo(&amostra[inicio..fim], enc);
        inicio = fim;
        if let Some((_, ate)) = comeco.data(Formato::Iso) {
            iso += 1;
            campos += usize::from(comeco.colunas(ate).is_some());
        } else if comeco.data(Formato::Colchetes).is_some() {
            colchetes += 1;
        }
    }
    let (formato, linhas) = if iso >= colchetes {
        (Formato::Iso, iso)
    } else {
        (Formato::Colchetes, colchetes)
    };
    let data = (linhas >= LINHAS_NECESSARIAS).then_some(formato);
    Reconhecido {
        data,
        campos: data == Some(Formato::Iso) && campos >= LINHAS_NECESSARIAS,
    }
}

/// Lê números de tamanho fixo e sinais, andando em `resto`.
struct Leitor<'a>(&'a [u8]);

impl Leitor<'_> {
    fn numero(&mut self, digitos: usize) -> Option<u32> {
        let (n, resto) = self.0.split_at_checked(digitos)?;
        let n = n.iter().try_fold(0, |v, b| {
            b.is_ascii_digit().then(|| v * 10 + u32::from(b - b'0'))
        })?;
        self.0 = resto;
        Some(n)
    }

    fn sinal(&mut self, opcoes: &[u8]) -> Option<u8> {
        let (b, resto) = self.0.split_first()?;
        opcoes.contains(b).then(|| {
            self.0 = resto;
            *b
        })
    }

    /// `HH:MM:SS`, com fração opcional, em milissegundos.
    fn hora(&mut self) -> Option<i64> {
        let hora = self.numero(2).filter(|h| *h < 24)?;
        self.sinal(b":")?;
        let minuto = self.numero(2).filter(|m| *m < 60)?;
        self.sinal(b":")?;
        // 60 é o segundo intercalado.
        let segundo = self.numero(2).filter(|s| *s <= 60)?;
        let mut total = i64::from((hora * 60 + minuto) * 60 + segundo) * 1000;
        let antes = self.0;
        if self.sinal(b".,").is_some() {
            let n = self.0.iter().take_while(|b| b.is_ascii_digit()).count();
            if n == 0 {
                self.0 = antes;
            } else {
                let casas = self.0[..n].iter().zip([100, 10, 1]);
                total += casas
                    .map(|(b, peso)| i64::from(b - b'0') * peso)
                    .sum::<i64>();
                self.0 = &self.0[n..];
            }
        }
        Some(total)
    }

    fn fuso(&mut self) -> Option<i16> {
        let antes = self.0;
        let mut ler = || {
            let sinal = self.sinal(b"+-Z")?;
            if sinal == b'Z' {
                return Some(0);
            }
            let horas = self.numero(2).filter(|h| *h <= 14)?;
            self.sinal(b":");
            let minutos = self.numero(2).filter(|m| *m < 60)?;
            let total = (horas * 60 + minutos) as i16;
            Some(if sinal == b'-' { -total } else { total })
        };
        let fuso = ler();
        if fuso.is_none() {
            self.0 = antes;
        }
        fuso
    }
}

fn ler_data(texto: &[u8], formato: Formato) -> Option<(Data, usize)> {
    let mut l = Leitor(texto);
    let (dia, hora);
    let fuso;
    match formato {
        Formato::Iso => {
            let ano = l.numero(4)?;
            l.sinal(b"-")?;
            let mes = l.numero(2)?;
            l.sinal(b"-")?;
            dia = dias(ano, mes, l.numero(2)?)?;
            l.sinal(b"T ")?;
            hora = l.hora()?;
            fuso = l.fuso();
            if l.0.first().is_some_and(u8::is_ascii_digit) {
                return None;
            }
        }
        Formato::Colchetes => {
            l.sinal(b"[")?;
            let quatro = texto.get(5) == Some(&b'/');
            let ano = if quatro {
                l.numero(4)?
            } else {
                ano_inteiro(l.numero(2)?)
            };
            l.sinal(b"/")?;
            let mes = l.numero(2)?;
            l.sinal(b"/")?;
            dia = dias(ano, mes, l.numero(2)?)?;
            l.sinal(b"@")?;
            hora = l.hora()?;
            fuso = l.fuso();
            l.sinal(b"]")?;
        }
    }
    let data = Data {
        instante: dia * DIA + hora,
        fuso,
    };
    Some((data, texto.len() - l.0.len()))
}

/// Dois dígitos: de 1970 a 2069.
pub(crate) fn ano_inteiro(ano: u32) -> u32 {
    if ano < 70 { 2000 + ano } else { 1900 + ano }
}

/// Dias desde 1970-01-01. `None` se a data não existe.
pub(crate) fn dias(ano: u32, mes: u32, dia: u32) -> Option<i64> {
    let bissexto = ano.is_multiple_of(4) && !ano.is_multiple_of(100) || ano.is_multiple_of(400);
    let maximo = match mes {
        2 if bissexto => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if !(1..=maximo).contains(&dia) {
        return None;
    }
    // Com o ano começando em março, o dia a mais fica no fim.
    let (ano, mes) = if mes > 2 {
        (i64::from(ano), i64::from(mes) - 3)
    } else {
        (i64::from(ano) - 1, i64::from(mes) + 9)
    };
    let do_ano = (153 * mes + 2) / 5 + i64::from(dia) - 1;
    let seculos = ano.div_euclid(400);
    let resto = ano.rem_euclid(400);
    Some(seculos * 146_097 + resto * 365 + resto / 4 - resto / 100 + do_ano - 719_468)
}

/// O contrário de `dias`: ano, mês e dia.
pub(crate) fn calendario(dias: i64) -> (i64, u32, u32) {
    let z = dias + 719_468;
    let seculos = z.div_euclid(146_097);
    let resto = z.rem_euclid(146_097);
    let ano = (resto - resto / 1460 + resto / 36_524 - resto / 146_096) / 365;
    let do_ano = resto - (365 * ano + ano / 4 - ano / 100);
    let mes = (5 * do_ano + 2) / 153;
    let dia = (do_ano - (153 * mes + 2) / 5 + 1) as u32;
    let mes = (if mes < 10 { mes + 3 } else { mes - 9 }) as u32;
    (seculos * 400 + ano + i64::from(mes <= 2), mes, dia)
}

#[cfg(test)]
mod testes {
    use super::*;
    use proptest::prelude::*;

    const UTF8: TextEncoding = TextEncoding::Utf8;
    const LINHA: &str =
        "2026-01-02T03:04:05.678-0300 1111111 2222222 4 AS-6 ROOT:a:00000001 CONN           Oi";

    fn data(t: &str, f: Formato) -> Option<(i64, Option<i16>)> {
        let c = Comeco::novo(t.as_bytes(), UTF8);
        c.data(f).map(|(d, _)| (d.instante, d.fuso))
    }

    fn colunas(t: &str) -> Option<[String; 3]> {
        let c = Comeco::novo(t.as_bytes(), UTF8);
        let (_, fim) = c.data(Formato::Iso)?;
        let k = c.colunas(fim)?;
        Some([k.pid, k.thread, k.sessao].map(|b| String::from_utf8_lossy(b).into_owned()))
    }

    #[test]
    fn dias_conhecidos() {
        assert_eq!(dias(1970, 1, 1), Some(0));
        assert_eq!(dias(2000, 3, 1), Some(11_017));
        assert_eq!(dias(2026, 1, 2), Some(20_455));
        assert_eq!(dias(2024, 2, 29), Some(19_782));
        for (a, m, d) in [
            (2026, 2, 29),
            (1900, 2, 29),
            (2026, 13, 1),
            (2026, 4, 31),
            (2026, 1, 0),
        ] {
            assert_eq!(dias(a, m, d), None, "{a}-{m}-{d}");
        }
    }

    #[test]
    fn datas_dos_dois_formatos() {
        let base = 20_455 * DIA + (3 * 3600 + 4 * 60 + 5) * 1000;
        for (t, ms, fuso) in [
            (LINHA, 678, Some(-180)),
            ("2026-01-02 03:04:05", 0, None),
            ("2026-01-02 03:04:05,6 x", 600, None),
            ("2026-01-02T03:04:05.678901Z", 678, Some(0)),
            ("2026-01-02T03:04:05+05:30 x", 0, Some(330)),
            ("2026-01-02 03:04:05.", 0, None),
            ("2026-01-02 03:04:05-abc", 0, None),
        ] {
            assert_eq!(data(t, Formato::Iso), Some((base + ms, fuso)), "{t}");
            assert_eq!(data(t, Formato::Colchetes), None);
        }
        for t in [
            "[26/01/02@03:04:05.678-0300] P-000001 T-000002 1 4GL -- Oi",
            "[2026/01/02@03:04:05.678-0300] P-1",
        ] {
            assert_eq!(data(t, Formato::Colchetes), Some((base + 678, Some(-180))));
            assert_eq!(data(t, Formato::Iso), None);
        }
    }

    #[test]
    fn o_que_nao_e_data() {
        for t in [
            "",
            "2026",
            " 2026-01-02 03:04:05",
            "2026-02-30 03:04:05",
            "2026-01-02 24:04:05",
            "2026-01-02 03:60:05",
            "2026-01-02 03:04",
            "2026-01-02x03:04:05",
            "2026-01-02 03:04:051",
            "[26/01/02@03:04:05.678-0300",
            "[26/13/02@03:04:05.678-0300]",
            "    em exemplo/pilha-0.p, linha 120",
        ] {
            assert_eq!(data(t, Formato::Iso), None, "{t}");
            assert_eq!(data(t, Formato::Colchetes), None, "{t}");
        }
    }

    #[test]
    fn colunas_do_agente() {
        let esperado = ["1111111", "2222222", "AS-6"].map(String::from);
        assert_eq!(colunas(LINHA), Some(esperado));
        let aux = "2026-01-02T03:04:05.678-0300 015282 7 2 AS-Aux-0 mtapsv:-:? CONN Oi";
        assert_eq!(colunas(aux).unwrap(), ["015282", "7", "AS-Aux-0"]);
        assert_eq!(colunas("2026-01-02 03:04:05 1 2 3 -").unwrap()[2], "-");
        for t in [
            "2026-01-02T03:04:05.678-0300 INFO [worker-1] oi",
            "2026-01-02T03:04:05.678-0300 1 2 AS-6 x",
            "2026-01-02T03:04:05.678-0300 1 - 4 AS-6",
            "2026-01-02T03:04:05.678-0300 1 2 4",
            "2026-01-02T03:04:05.678-0300",
            "2026-01-02T03:04:05x 1 2 4 AS-6",
        ] {
            assert_eq!(colunas(t), None, "{t}");
        }
    }

    #[test]
    fn coluna_cortada_nao_conta() {
        let enorme = format!("2026-01-02 03:04:05 1 2 3 {}", "x".repeat(2 * LIMITE));
        assert_eq!(colunas(&enorme), None);
        let longa = format!("2026-01-02 03:04:05 1 2 3 AS-6 {}", "x".repeat(2 * LIMITE));
        assert_eq!(colunas(&longa).unwrap()[2], "AS-6");
    }

    #[test]
    fn outras_codificacoes() {
        let texto = "2026-01-02 03:04:05 1 2 3 SESSÃO x";
        let le: Vec<u8> = texto.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = texto.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let ansi: Vec<u8> = texto.chars().map(|c| c as u8).collect();
        for (bytes, enc) in [
            (le, TextEncoding::Utf16Le),
            (be, TextEncoding::Utf16Be),
            (ansi, TextEncoding::Windows1252),
        ] {
            let c = Comeco::novo(&bytes, enc);
            let (_, fim) = c.data(Formato::Iso).unwrap();
            assert_eq!(
                c.colunas(fim).unwrap().sessao,
                "SESSÃO".as_bytes(),
                "{enc:?}"
            );
        }
    }

    #[test]
    fn reconhece_o_formato_pela_maioria() {
        let ver = |t: &str| reconhecer(t.as_bytes(), UTF8);
        let pilha = format!("inicio\n{LINHA}\n  em a.p\n{LINHA}\n");
        let com_campos = Reconhecido {
            data: Some(Formato::Iso),
            campos: true,
        };
        assert_eq!(ver(&pilha), com_campos);
        assert_eq!(ver(LINHA), Reconhecido::default(), "uma linha só");
        let comum = "2026-01-02 03:04:05 INFO oi\n".repeat(3);
        assert_eq!(ver(&comum).data, Some(Formato::Iso));
        assert!(!ver(&comum).campos);
        let banco = "[2026/01/02@03:04:05.678-0300] P-1\n".repeat(3) + LINHA;
        assert_eq!(ver(&banco).data, Some(Formato::Colchetes));
        assert_eq!(ver("nada\naqui\n"), Reconhecido::default());
    }

    proptest! {
        #[test]
        fn calendario_desfaz_dias(d in -200_000i64..3_000_000) {
            let (ano, mes, dia) = calendario(d);
            prop_assume!((0..10_000).contains(&ano));
            prop_assert_eq!(dias(ano as u32, mes, dia), Some(d));
        }

        #[test]
        fn bytes_quaisquer_nao_quebram(
            mut b in prop::collection::vec(any::<u8>(), 0..80),
            corte in 0usize..90,
            enc in prop::sample::select(vec![
                TextEncoding::Utf8, TextEncoding::Windows1252,
                TextEncoding::Utf16Le, TextEncoding::Utf16Be,
            ]),
        ) {
            let mut linha = LINHA.as_bytes()[..corte.min(LINHA.len())].to_vec();
            linha.append(&mut b);
            let c = Comeco::novo(&linha, enc);
            for f in [Formato::Iso, Formato::Colchetes] {
                if let Some((_, fim)) = c.data(f) {
                    c.colunas(fim);
                }
            }
            reconhecer(&linha, enc);
        }
    }
}
