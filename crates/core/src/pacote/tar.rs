//! Cabeçalhos de um `.tar`: cada arquivo tem um bloco de 512 bytes antes do conteúdo, e só
//! passando por todos se conhece a lista.
//!
//! O texto pode vir aos poucos: `quer` diz o que ler a seguir, e `receber` interpreta.

use std::ops::Range;

use super::{Entrada, Impedimento, nome_para_mostrar};

const BLOCO: usize = 512;
/// Nomes compridos vêm em um conteúdo à parte. Um maior que isto é ignorado sem ser lido.
const NOME_MAXIMO: u64 = 64 << 10;

/// O próximo trecho a ler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Quer {
    pub onde: u64,
    pub n: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lendo {
    Cabecalho,
    /// Nome comprido do próximo arquivo, no formato GNU.
    NomeLongo,
    /// Campos do próximo arquivo, no formato PAX.
    Pax,
    /// Continuação do mapa de um arquivo esparso, no formato GNU antigo.
    Mapa,
    Fim,
}

/// O que um cabeçalho extra diz do próximo arquivo.
#[derive(Default)]
struct Extra {
    nome: Option<Vec<u8>>,
    tamanho: Option<u64>,
    esparso: bool,
}

pub(super) struct Cabecalhos {
    onde: u64,
    n: usize,
    lendo: Lendo,
    extra: Extra,
    /// Cabeçalho seguinte ao trecho que está sendo lido.
    depois: u64,
}

/// Um arquivo encontrado e onde está o conteúdo dele.
pub(super) type Achado = (Entrada, Range<u64>);

/// O começo de um arquivo é um cabeçalho de `.tar`?
pub(super) fn e_tar(comeco: &[u8]) -> bool {
    comeco.get(..BLOCO).is_some_and(|b| b[0] != 0 && confere(b))
}

/// Números em octal ou, nos grandes, em binário com o primeiro bit ligado.
fn numero(campo: &[u8]) -> Option<u64> {
    if campo[0] & 0x80 != 0 {
        let mut n = u64::from(campo[0] & 0x7F);
        for b in &campo[1..] {
            n = n.checked_mul(256)?.checked_add(u64::from(*b))?;
        }
        return Some(n);
    }
    let texto = std::str::from_utf8(campo).ok()?;
    let texto = texto.trim_matches(|c| c == ' ' || c == '\0');
    if texto.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(texto, 8).ok()
}

/// A soma do cabeçalho conta o próprio campo como espaços. Programas antigos somavam com sinal.
fn confere(b: &[u8]) -> bool {
    let bytes = || {
        let campo = |i| (148..156).contains(&i);
        (0..BLOCO).map(move |i| if campo(i) { b' ' } else { b[i] })
    };
    let sem_sinal: i64 = bytes().map(i64::from).sum();
    let com_sinal: i64 = bytes().map(|b| i64::from(b.cast_signed())).sum();
    let campo = &b[148..156];
    if campo.iter().all(|c| matches!(c, 0 | b' ')) {
        return false;
    }
    let soma = numero(campo).and_then(|n| i64::try_from(n).ok());
    soma == Some(sem_sinal) || soma == Some(com_sinal)
}

fn ate_o_zero(campo: &[u8]) -> &[u8] {
    let fim = campo.iter().position(|b| *b == 0);
    &campo[..fim.unwrap_or(campo.len())]
}

fn em_texto(nome: &[u8]) -> String {
    match std::str::from_utf8(nome) {
        Ok(n) => n.to_owned(),
        Err(_) => nome.iter().map(|b| char::from(*b)).collect(),
    }
}

impl Cabecalhos {
    pub fn novos() -> Self {
        Self {
            onde: 0,
            n: BLOCO,
            lendo: Lendo::Cabecalho,
            extra: Extra::default(),
            depois: 0,
        }
    }

    /// `None` depois do fim da lista.
    pub fn quer(&self) -> Option<Quer> {
        (self.lendo != Lendo::Fim).then_some(Quer {
            onde: self.onde,
            n: self.n,
        })
    }

    /// Interpreta o que `quer` pediu. `Err` é um pacote danificado: a lista para ali.
    pub fn receber(&mut self, b: &[u8]) -> Result<Option<Achado>, ()> {
        match self.lendo {
            Lendo::Fim => return Ok(None),
            Lendo::Cabecalho => return self.cabecalho(b),
            Lendo::NomeLongo => self.extra.nome = Some(ate_o_zero(b).to_vec()),
            Lendo::Pax => self.extra.campos_pax(b),
            Lendo::Mapa => {
                // Os blocos do mapa ficam entre o cabeçalho e o conteúdo.
                self.onde += BLOCO as u64;
                self.depois = self.depois.checked_add(BLOCO as u64).ok_or(())?;
                if b[504] != 0 {
                    return Ok(None);
                }
            }
        }
        self.proximo_cabecalho(self.depois);
        Ok(None)
    }

    pub fn parar(&mut self) {
        self.lendo = Lendo::Fim;
    }

    fn proximo_cabecalho(&mut self, onde: u64) {
        (self.onde, self.n, self.lendo) = (onde, BLOCO, Lendo::Cabecalho);
    }

    fn cabecalho(&mut self, b: &[u8]) -> Result<Option<Achado>, ()> {
        if b.iter().all(|b| *b == 0) {
            self.lendo = Lendo::Fim;
            return Ok(None);
        }
        if !confere(b) {
            self.parar();
            return Err(());
        }
        let tipo = b[156];
        let inicio = self.onde + BLOCO as u64;
        let e_extra = matches!(tipo, b'L' | b'K' | b'x' | b'g');
        // O tamanho do PAX vale para o arquivo, e não para outro cabeçalho extra.
        let declarado = self.extra.tamanho.filter(|_| !e_extra);
        // Pastas e atalhos podem declarar um tamanho sem ter conteúdo.
        let sem_conteudo = matches!(tipo, b'1'..=b'6');
        let tamanho = if sem_conteudo {
            Some(0)
        } else {
            declarado.or_else(|| numero(&b[124..136]))
        };
        let ate = |n: u64| inicio.checked_add(n.checked_next_multiple_of(BLOCO as u64)?);
        let Some((tamanho, depois)) = tamanho.and_then(|t| Some((t, ate(t)?))) else {
            self.parar();
            return Err(());
        };
        if e_extra {
            let lendo = match tipo {
                b'L' => Some(Lendo::NomeLongo),
                b'x' => Some(Lendo::Pax),
                _ => None, // destino de um atalho ou campos que valem para todos
            };
            match lendo.filter(|_| (1..=NOME_MAXIMO).contains(&tamanho)) {
                Some(l) => {
                    (self.onde, self.n, self.lendo) = (inicio, tamanho as usize, l);
                    self.depois = depois;
                }
                None => self.proximo_cabecalho(depois),
            }
            return Ok(None);
        }
        let extra = std::mem::take(&mut self.extra);
        let nome = em_texto(&extra.nome.unwrap_or_else(|| nome_curto(b)));
        let impedimento = match tipo {
            b'5' | b'D' => Some(Impedimento::Pasta),
            _ if nome.ends_with('/') => Some(Impedimento::Pasta),
            b'1' | b'2' => Some(Impedimento::Atalho),
            b'3' | b'4' | b'6' | b'V' | b'M' => Some(Impedimento::Especial),
            b'S' => Some(Impedimento::Esparso),
            _ if extra.esparso => Some(Impedimento::Esparso),
            _ => None,
        };
        // No formato GNU antigo, mapas longos de um arquivo esparso continuam em outros blocos.
        let mapa_continua = tipo == b'S' && b[482] != 0;
        self.proximo_cabecalho(depois);
        if mapa_continua {
            (self.onde, self.lendo, self.depois) = (inicio, Lendo::Mapa, depois);
        }
        let entrada = Entrada {
            nome: nome_para_mostrar(&nome),
            tamanho: Some(tamanho),
            impedimento,
        };
        Ok(Some((entrada, inicio..inicio + tamanho)))
    }
}

/// Até 100 bytes; no formato `ustar`, com mais 155 de pasta.
fn nome_curto(b: &[u8]) -> Vec<u8> {
    let nome = ate_o_zero(&b[..100]);
    let pasta = ate_o_zero(&b[345..500]);
    if b[257..263] == *b"ustar\0" && !pasta.is_empty() {
        [pasta, b"/", nome].concat()
    } else {
        nome.to_vec()
    }
}

impl Extra {
    /// Linhas como `27 path=pasta/arquivo.log\n`, com o próprio tamanho na frente.
    fn campos_pax(&mut self, mut b: &[u8]) {
        while let Some(espaco) = b.iter().position(|c| *c == b' ') {
            let n = std::str::from_utf8(&b[..espaco]).ok();
            let n = n.and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
            let Some(campo) = b.get(espaco + 1..n) else {
                return;
            };
            b = &b[n..];
            let campo = campo.strip_suffix(b"\n").unwrap_or(campo);
            let Some(igual) = campo.iter().position(|c| *c == b'=') else {
                continue;
            };
            let (chave, valor) = (&campo[..igual], &campo[igual + 1..]);
            match chave {
                // Em um arquivo esparso, `path` é um nome provisório.
                b"path" if self.nome.is_none() => self.nome = Some(valor.to_vec()),
                b"GNU.sparse.name" => self.nome = Some(valor.to_vec()),
                b"size" => {
                    let texto = std::str::from_utf8(valor).ok();
                    self.tamanho = texto.and_then(|t| t.parse().ok());
                }
                _ => {}
            }
            self.esparso |= chave.starts_with(b"GNU.sparse.");
        }
    }
}

#[cfg(test)]
pub(super) mod testes;
