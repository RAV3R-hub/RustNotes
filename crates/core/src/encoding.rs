//! Detecção de codificação e conversão para texto.

use std::borrow::Cow;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl TextEncoding {
    pub fn is_utf16(self) -> bool {
        matches!(self, Self::Utf16Le | Self::Utf16Be)
    }

    /// Converte para texto; bytes inválidos viram `U+FFFD`.
    pub(crate) fn decodificar(self, bytes: &[u8]) -> Cow<'_, str> {
        self.tabela().decode_without_bom_handling(bytes).0
    }

    /// O erro é o primeiro caractere que não existe nesta codificação.
    pub(crate) fn codificar(self, texto: &str) -> Result<Vec<u8>, char> {
        match self {
            Self::Utf8 => Ok(texto.as_bytes().to_vec()),
            Self::Utf16Le => Ok(texto.encode_utf16().flat_map(u16::to_le_bytes).collect()),
            Self::Utf16Be => Ok(texto.encode_utf16().flat_map(u16::to_be_bytes).collect()),
            Self::Windows1252 => {
                let (bytes, _, falhou) = WINDOWS_1252.encode(texto);
                if !falhou {
                    return Ok(bytes.into_owned());
                }
                let falta = |c: &char| WINDOWS_1252.encode(c.encode_utf8(&mut [0; 4])).2;
                Err(texto.chars().find(falta).unwrap_or_default())
            }
        }
    }

    /// Para textos que chegam em partes.
    pub(crate) fn decodificador(self) -> encoding_rs::Decoder {
        self.tabela().new_decoder_without_bom_handling()
    }

    fn tabela(self) -> &'static Encoding {
        match self {
            Self::Utf8 => UTF_8,
            Self::Utf16Le => UTF_16LE,
            Self::Utf16Be => UTF_16BE,
            Self::Windows1252 => WINDOWS_1252,
        }
    }
}

pub struct Detected {
    pub encoding: TextEncoding,
    pub bom_len: u64,
}

/// Decide a codificação pelo início do arquivo (até 64 KB).
pub fn detect(head: &[u8]) -> Detected {
    let com_bom = |encoding, bom_len| Detected { encoding, bom_len };
    if head.starts_with(b"\xEF\xBB\xBF") {
        return com_bom(TextEncoding::Utf8, 3);
    }
    if head.starts_with(b"\xFF\xFE") {
        return com_bom(TextEncoding::Utf16Le, 2);
    }
    if head.starts_with(b"\xFE\xFF") {
        return com_bom(TextEncoding::Utf16Be, 2);
    }
    com_bom(sem_bom(head), 0)
}

fn sem_bom(head: &[u8]) -> TextEncoding {
    // Texto ocidental em UTF-16 tem zeros quase só nas posições pares ou só nas ímpares.
    let proporcao = |paridade: usize| {
        let total = head.iter().skip(paridade).step_by(2).count().max(1);
        let zeros = head.iter().skip(paridade).step_by(2);
        zeros.filter(|b| **b == 0).count() as f64 / total as f64
    };
    let (pares, impares) = (proporcao(0), proporcao(1));
    if impares > 0.40 && pares < 0.05 {
        return TextEncoding::Utf16Le;
    }
    if pares > 0.40 && impares < 0.05 {
        return TextEncoding::Utf16Be;
    }
    match std::str::from_utf8(head) {
        Ok(_) => TextEncoding::Utf8,
        // Sem `error_len`, o único problema é um caractere cortado no fim do trecho.
        Err(e) if e.error_len().is_none() => TextEncoding::Utf8,
        Err(_) => TextEncoding::Windows1252,
    }
}

/// Converte uma linha para a tela: sem a quebra final e sem caracteres de controle.
pub fn decode_for_display(bytes: &[u8], enc: TextEncoding) -> String {
    let texto = enc.decodificar(bytes);
    let texto = match texto.strip_suffix('\n') {
        Some(t) => t.strip_suffix('\r').unwrap_or(t),
        None => &*texto,
    };
    texto
        .chars()
        .map(|c| if c.is_control() && c != '\t' { '·' } else { c })
        .collect()
}

/// Quantos bytes ocupam os primeiros `n` caracteres, contados como em `decode_for_display`.
pub(crate) fn bytes_de_caracteres(bytes: &[u8], enc: TextEncoding, n: usize) -> usize {
    match enc {
        TextEncoding::Windows1252 => n.min(bytes.len()),
        TextEncoding::Utf8 => {
            let mut faltam = n;
            let mut pos = 0;
            for parte in bytes.utf8_chunks() {
                for c in parte.valid().chars() {
                    if faltam == 0 {
                        return pos;
                    }
                    faltam -= 1;
                    pos += c.len_utf8();
                }
                if faltam == 0 {
                    return pos;
                }
                // Cada sequência inválida aparece como um símbolo só.
                if !parte.invalid().is_empty() {
                    faltam -= 1;
                    pos += parte.invalid().len();
                }
            }
            pos
        }
        TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
            let unidades = bytes.as_chunks::<2>().0.iter().map(|b| match enc {
                TextEncoding::Utf16Le => u16::from_le_bytes(*b),
                _ => u16::from_be_bytes(*b),
            });
            let inteiros = char::decode_utf16(unidades).map(|c| c.map_or(2, |c| 2 * c.len_utf16()));
            // Um byte que sobra no fim também aparece como um símbolo.
            let resto = (bytes.len() % 2 == 1).then_some(1);
            inteiros.chain(resto).take(n).sum()
        }
    }
}

/// Posições logo após cada quebra; `base` é a posição absoluta de `bytes[0]`.
pub fn newline_ends(bytes: &[u8], base: u64, enc: TextEncoding) -> impl Iterator<Item = u64> {
    memchr::memchr_iter(b'\n', bytes).filter_map(move |i| {
        let pos = base + i as u64;
        match enc {
            TextEncoding::Utf8 | TextEncoding::Windows1252 => Some(pos + 1),
            TextEncoding::Utf16Le => {
                (pos.is_multiple_of(2) && bytes.get(i + 1) == Some(&0)).then_some(pos + 2)
            }
            TextEncoding::Utf16Be => {
                (!pos.is_multiple_of(2) && i > 0 && bytes[i - 1] == 0).then_some(pos + 1)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecta() {
        assert_eq!(detect(b"\xEF\xBB\xBFoi").bom_len, 3);
        assert_eq!(detect("ação".as_bytes()).encoding, TextEncoding::Utf8);
        assert_eq!(detect(b"a\xE7\xE3o ").encoding, TextEncoding::Windows1252);
        assert_eq!(detect(b"\xFF\xFEo\0").encoding, TextEncoding::Utf16Le);
        assert_eq!(detect(b"l\0o\0g\0\n\0").encoding, TextEncoding::Utf16Le);
        // UTF-8 cortado no meio de um caractere continua sendo UTF-8
        assert_eq!(detect(b"a\xC3\xA7\xC3").encoding, TextEncoding::Utf8);
    }

    #[test]
    fn detecta_casos_de_borda() {
        assert_eq!(detect(b"").encoding, TextEncoding::Utf8);
        assert_eq!(detect(&[0; 4096]).encoding, TextEncoding::Utf8);
        assert_eq!(detect(b"\xFE\xFF\0o").encoding, TextEncoding::Utf16Be);
        assert_eq!(detect(b"\xFE\xFF\0o").bom_len, 2);
        assert_eq!(detect(b"\0l\0o\0g\0\n").encoding, TextEncoding::Utf16Be);
        assert_eq!(detect(b"abc").bom_len, 0);
    }

    #[test]
    fn exibe_sem_quebrar_a_tela() {
        assert_eq!(
            decode_for_display(b"a\0b\x1Bc\td\r\n", TextEncoding::Utf8),
            "a·b·c\td"
        );
        assert_eq!(
            decode_for_display(b"a\xFFb", TextEncoding::Utf8),
            "a\u{FFFD}b"
        );
    }

    #[test]
    fn exibe_outras_codificacoes() {
        assert_eq!(
            decode_for_display(b"\xE7\x80\n", TextEncoding::Windows1252),
            "ç€"
        );
        assert_eq!(
            decode_for_display(b"o\0\xE7\0\r\0\n\0", TextEncoding::Utf16Le),
            "oç"
        );
        assert_eq!(
            decode_for_display(b"\0o\0\xE7\0\n", TextEncoding::Utf16Be),
            "oç"
        );
        // Só a última quebra sai
        assert_eq!(decode_for_display(b"a\n\n", TextEncoding::Utf8), "a·");
    }

    #[test]
    fn quebra_em_utf16_exige_alinhamento() {
        // U+0A41 contém o byte 0x0A, mas não é uma quebra
        let b = [0x41, 0x0A, 0x0A, 0x00];
        assert_eq!(
            newline_ends(&b, 0, TextEncoding::Utf16Le).collect::<Vec<_>>(),
            vec![4]
        );
        let b = [0x0A, 0x41, 0x00, 0x0A];
        assert_eq!(
            newline_ends(&b, 0, TextEncoding::Utf16Be).collect::<Vec<_>>(),
            vec![4]
        );
    }

    #[test]
    fn quebras_usam_posicao_absoluta() {
        let ends = |b: &[u8], base, e| newline_ends(b, base, e).collect::<Vec<_>>();
        assert_eq!(ends(b"a\nb\n", 100, TextEncoding::Utf8), vec![102, 104]);
        // Começando em posição ímpar, o primeiro byte é metade de outro caractere
        assert_eq!(
            ends(&[0x00, 0x0A, 0x00], 7, TextEncoding::Utf16Le),
            vec![10]
        );
        // Quebra incompleta no fim do trecho não conta
        assert_eq!(ends(&[0x0A], 0, TextEncoding::Utf16Le), Vec::<u64>::new());
    }
}
