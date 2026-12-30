//! Termo de busca compilado, com memória limitada.

use std::ops::Range;

use regex::bytes::{Regex, RegexBuilder};
use regex_syntax::ParserBuilder;
use regex_syntax::hir::Look;

use crate::encoding::TextEncoding;

const LIMITE_DA_REGEX: usize = 2 << 20;
const LIMITE_DO_TEXTO: usize = 64 << 10;
const GRANDE_DEMAIS: &str = "O termo é grande demais.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Consulta {
    pub texto: String,
    pub regex: bool,
    pub diferenciar_maiusculas: bool,
}

pub struct Padrao {
    regex: Regex,
    enc: TextEncoding,
    /// `\A` e `\z` só têm sentido com a linha isolada.
    pub(crate) so_por_linha: bool,
}

impl Padrao {
    /// O erro é uma mensagem pronta para a tela.
    pub fn novo(c: &Consulta, enc: TextEncoding) -> Result<Self, String> {
        if c.texto.len() > LIMITE_DO_TEXTO {
            return Err(GRANDE_DEMAIS.into());
        }
        let texto = if c.regex {
            c.texto.clone()
        } else {
            regex::escape(&c.texto)
        };
        let regex = RegexBuilder::new(&texto)
            .case_insensitive(!c.diferenciar_maiusculas)
            .multi_line(true)
            .crlf(true)
            .size_limit(LIMITE_DA_REGEX)
            .dfa_size_limit(LIMITE_DA_REGEX)
            .build()
            .map_err(|e| match e {
                regex::Error::CompiledTooBig(_) => GRANDE_DEMAIS.to_owned(),
                e => {
                    let e = e.to_string();
                    let motivo = e.lines().last().unwrap_or_default();
                    let motivo = motivo.strip_prefix("error: ").unwrap_or(motivo);
                    format!("Regex inválida: {motivo}")
                }
            })?;
        let hir = ParserBuilder::new()
            .utf8(false)
            .multi_line(true)
            .crlf(true)
            .build()
            .parse(&texto)
            .map_err(|_| GRANDE_DEMAIS.to_owned())?;
        let ancoras = hir.properties().look_set();
        Ok(Self {
            regex,
            enc,
            so_por_linha: ancoras.contains(Look::Start) || ancoras.contains(Look::End),
        })
    }

    /// Testa os bytes originais de uma linha, sem a quebra.
    pub fn casa(&self, linha: &[u8]) -> bool {
        match self.enc {
            TextEncoding::Utf8 => self.regex.is_match(linha),
            enc => self.regex.is_match(enc.decodificar(linha).as_bytes()),
        }
    }

    /// Primeira ocorrência em `bytes` a partir de `de`. Só para texto compatível com UTF-8.
    pub(crate) fn achar(&self, bytes: &[u8], de: usize) -> Option<Range<usize>> {
        self.regex.find_at(bytes, de).map(|m| m.range())
    }

    /// Trechos a destacar em um texto já convertido para a tela.
    pub fn destaques(&self, texto: &str) -> Vec<Range<usize>> {
        self.regex
            .find_iter(texto.as_bytes())
            .map(|m| m.range())
            .filter(|r| {
                !r.is_empty() && texto.is_char_boundary(r.start) && texto.is_char_boundary(r.end)
            })
            .collect()
    }
}

#[cfg(test)]
mod testes;
