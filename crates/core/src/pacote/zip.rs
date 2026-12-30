//! Lista de um `.zip`, que fica no fim do arquivo, com `Zip64`.
//!
//! A biblioteca `zip` guarda as entradas pelo nome, e nomes repetidos sumiriam da lista. Ela
//! também não limita a memória da lista. Por isso, a leitura é feita aqui.

use std::io;
use std::ops::Range;
use std::sync::Arc;

use super::descompactado::Alvo;
use super::fluxo::{Metodo, danificado, incompleto};
use super::{Entrada, Impedimento, MAXIMO_DE_ENTRADAS, nome_para_mostrar};
use crate::source::ByteSource;

/// Registro do fim, sem o comentário, que tem até 64 KB.
const FIM: usize = 22;
const LOCALIZADOR_64: usize = 20;
const FIM_64: usize = 56;
const CENTRAL: usize = 46;
const LOCAL: usize = 30;
const LISTA_MAXIMA: u64 = 32 << 20;

/// Onde está uma entrada, segundo a lista.
pub(super) struct Interna {
    /// Posição do cabeçalho que vem antes do conteúdo.
    cabecalho: u64,
    compactado: u64,
    tamanho: u64,
    crc: u32,
    metodo: u16,
}

pub(super) struct Lista {
    pub entradas: Vec<Entrada>,
    pub internas: Vec<Interna>,
}

fn u16_em(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_em(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn u64_em(b: &[u8], i: usize) -> u64 {
    u64::from(u32_em(b, i)) | u64::from(u32_em(b, i + 4)) << 32
}

fn ler(fonte: &dyn ByteSource, onde: u64, n: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![0; n];
    let mut lidos = 0;
    while lidos < n {
        match fonte.read_at(onde + lidos as u64, &mut b[lidos..])? {
            0 => return Err(incompleto()),
            k => lidos += k,
        }
    }
    Ok(b)
}

/// Lê em sequência, em blocos.
struct EmSequencia<'a> {
    fonte: &'a dyn ByteSource,
    pos: u64,
    fim: u64,
    buf: Vec<u8>,
    usados: usize,
}

impl EmSequencia<'_> {
    /// Os próximos `n` bytes, com `n` de até 64 KB por campo.
    fn pegar(&mut self, n: usize) -> io::Result<&[u8]> {
        if self.buf.len() - self.usados < n {
            self.buf.drain(..self.usados);
            self.usados = 0;
            let falta = self.fim.saturating_sub(self.pos);
            let ler_mais = (n - self.buf.len()).max(64 << 10) as u64;
            let mais = ler(self.fonte, self.pos, ler_mais.min(falta) as usize)?;
            self.pos += mais.len() as u64;
            self.buf.extend(mais);
            if self.buf.len() < n {
                return Err(danificado());
            }
        }
        self.usados += n;
        Ok(&self.buf[self.usados - n..self.usados])
    }
}

/// Onde a lista está e quanto somar às posições, se houver algo antes do pacote.
struct Localizada {
    inicio: u64,
    tamanho: u64,
    quantas: u64,
    prefixo: u64,
}

fn localizar(fonte: &dyn ByteSource) -> io::Result<Localizada> {
    let sem_lista = || {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "o pacote está incompleto ou danificado: a lista de arquivos, que fica no fim, não \
             foi encontrada",
        )
    };
    let len = fonte.len()?;
    let n = len.min((FIM + (64 << 10)) as u64) as usize;
    let cauda = ler(fonte, len - n as u64, n)?;
    let base = len - n as u64;
    // O comentário deve terminar junto com o arquivo; se nenhum terminar, vale o último.
    let candidatos: Vec<usize> = (0..=n.checked_sub(FIM).ok_or_else(sem_lista)?)
        .rev()
        .filter(|i| cauda[*i..].starts_with(b"PK\x05\x06"))
        .filter(|i| i + FIM + usize::from(u16_em(&cauda, i + 20)) <= n)
        .collect();
    let exato = |i: &&usize| **i + FIM + usize::from(u16_em(&cauda, **i + 20)) == n;
    let i = *candidatos
        .iter()
        .find(exato)
        .or(candidatos.first())
        .ok_or_else(sem_lista)?;
    let r = &cauda[i..];
    let (mut disco, mut disco_da_lista) = (u32::from(u16_em(r, 4)), u32::from(u16_em(r, 6)));
    let mut quantas = u64::from(u16_em(r, 10));
    let mut tamanho = u64::from(u32_em(r, 12));
    let mut declarado = u64::from(u32_em(r, 16));
    let mut fim_da_lista = base + i as u64;

    let onde_64 = fim_da_lista.checked_sub(LOCALIZADOR_64 as u64);
    if let Some(onde_64) = onde_64 {
        let l = ler(fonte, onde_64, LOCALIZADOR_64)?;
        if l.starts_with(b"PK\x06\x07") {
            // Com algo antes do pacote, a posição declarada fica atrás; o lugar comum é aqui.
            let comum = onde_64.checked_sub(FIM_64 as u64);
            let achado = [Some(u64_em(&l, 8)), comum]
                .into_iter()
                .flatten()
                .filter(|p| *p < onde_64)
                .find_map(|p| {
                    let b = ler(fonte, p, FIM_64).ok()?;
                    b.starts_with(b"PK\x06\x06").then_some((p, b))
                });
            let (p, b) = achado.ok_or_else(danificado)?;
            (disco, disco_da_lista) = (u32_em(&b, 16), u32_em(&b, 20));
            quantas = u64_em(&b, 32);
            tamanho = u64_em(&b, 40);
            declarado = u64_em(&b, 48);
            fim_da_lista = p;
        }
    }
    if disco != 0 || disco_da_lista != 0 {
        return Err(io::Error::other(
            "o pacote está dividido em várias partes, o que não é suportado",
        ));
    }
    if quantas > MAXIMO_DE_ENTRADAS as u64 || tamanho > LISTA_MAXIMA {
        return Err(io::Error::other(format!(
            "o pacote tem arquivos demais: {quantas}. O limite é {MAXIMO_DE_ENTRADAS}"
        )));
    }
    let inicio = fim_da_lista.checked_sub(tamanho).ok_or_else(danificado)?;
    let e_lista = |p: u64| quantas == 0 || ler(fonte, p, 4).is_ok_and(|b| b == *b"PK\x01\x02");
    let inicio = [inicio, declarado]
        .into_iter()
        .find(|p| e_lista(*p))
        .ok_or_else(danificado)?;
    Ok(Localizada {
        inicio,
        tamanho,
        quantas,
        prefixo: inicio.saturating_sub(declarado),
    })
}

pub(super) fn listar(fonte: &Arc<dyn ByteSource>) -> io::Result<Lista> {
    let l = localizar(&**fonte)?;
    let mut lista = Lista {
        entradas: Vec::new(),
        internas: Vec::new(),
    };
    let mut s = EmSequencia {
        fonte: &**fonte,
        pos: l.inicio,
        fim: l.inicio + l.tamanho,
        buf: Vec::new(),
        usados: 0,
    };
    for _ in 0..l.quantas {
        let c: [u8; CENTRAL] = s.pegar(CENTRAL)?.try_into().map_err(|_| danificado())?;
        if !c.starts_with(b"PK\x01\x02") {
            return Err(danificado());
        }
        let nome = s.pegar(u16_em(&c, 28).into())?.to_vec();
        let extra = s.pegar(u16_em(&c, 30).into())?.to_vec();
        s.pegar(u16_em(&c, 32).into())?; // comentário
        let mut z = Interna {
            cabecalho: u32_em(&c, 42).into(),
            compactado: u32_em(&c, 20).into(),
            tamanho: u32_em(&c, 24).into(),
            crc: u32_em(&c, 16),
            metodo: u16_em(&c, 10),
        };
        let mut nome_unicode = None;
        for (id, dados) in campos(&extra) {
            match id {
                1 => z.ampliar(dados),
                // Só vale se foi feito para este nome, e não para um anterior.
                0x7075 if dados.len() > 5 && u32_em(dados, 1) == crc32fast::hash(&nome) => {
                    nome_unicode = std::str::from_utf8(&dados[5..]).ok();
                }
                _ => {}
            }
        }
        z.cabecalho = z.cabecalho.saturating_add(l.prefixo);
        let opcoes = u16_em(&c, 8);
        let nome = match (nome_unicode, std::str::from_utf8(&nome)) {
            (Some(n), _) | (None, Ok(n)) => n.to_owned(),
            _ if opcoes & 0x800 != 0 => String::from_utf8_lossy(&nome).into_owned(),
            _ => cp850(&nome),
        };
        // No Unix, o tipo do arquivo fica nos 16 bits de cima.
        let atalho = c[5] == 3 && u32_em(&c, 38) >> 28 == 0xA;
        let impedimento = if nome.ends_with(['/', '\\']) {
            Some(Impedimento::Pasta)
        } else if opcoes & 1 != 0 {
            Some(Impedimento::Senha)
        } else if atalho {
            Some(Impedimento::Atalho)
        } else if !matches!(z.metodo, 0 | 8 | 9) {
            Some(Impedimento::Compressao)
        } else {
            None
        };
        lista.entradas.push(Entrada {
            nome: nome_para_mostrar(&nome),
            tamanho: Some(z.tamanho),
            impedimento,
        });
        lista.internas.push(z);
    }
    Ok(lista)
}

/// Campos opcionais: identificador e conteúdo. Para no primeiro que não couber.
fn campos(mut extra: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let id = extra.get(..4)?;
        let (id, n) = (u16_em(id, 0), usize::from(u16_em(id, 2)));
        let dados = extra.get(4..4 + n)?;
        extra = &extra[4 + n..];
        Some((id, dados))
    })
}

impl Interna {
    /// O campo do Zip64 só traz, nesta ordem, o que não coube nos campos comuns.
    fn ampliar(&mut self, mut dados: &[u8]) {
        for v in [&mut self.tamanho, &mut self.compactado, &mut self.cabecalho] {
            if *v == u64::from(u32::MAX) && dados.len() >= 8 {
                *v = u64_em(dados, 0);
                dados = &dados[8..];
            }
        }
    }

    /// Faixa do conteúdo e, se ele está compactado, como ler.
    ///
    /// O conteúdo começa depois de um segundo cabeçalho, que tem tamanho próprio.
    pub fn onde(&self, fonte: &dyn ByteSource) -> io::Result<(Range<u64>, Option<Alvo>)> {
        let c = ler(fonte, self.cabecalho, LOCAL)?;
        if !c.starts_with(b"PK\x03\x04") {
            return Err(danificado());
        }
        let nomes = u64::from(u16_em(&c, 26)) + u64::from(u16_em(&c, 28));
        let inicio = self.cabecalho + LOCAL as u64 + nomes;
        let fim = inicio.checked_add(self.compactado);
        let fim = fim.filter(|f| fonte.len().is_ok_and(|len| *f <= len));
        let faixa = inicio..fim.ok_or_else(danificado)?;
        let metodo = match self.metodo {
            0 => return Ok((faixa, None)),
            9 => Metodo::Deflate64,
            _ => Metodo::Deflate,
        };
        let alvo = Alvo {
            faixa: faixa.clone(),
            metodo,
            esperado: Some((self.crc, self.tamanho)),
        };
        Ok((faixa, Some(alvo)))
    }
}

/// Nomes sem indicação de codificação, como os do Windows em português.
fn cp850(bytes: &[u8]) -> String {
    const ALTOS: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐\
        └┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{AD}±‗¾¶§÷¸°¨·¹³²■\u{A0}";
    let converter = |b: &u8| match b {
        0..0x80 => char::from(*b),
        _ => ALTOS.chars().nth(usize::from(b - 0x80)).unwrap_or('·'),
    };
    bytes.iter().map(converter).collect()
}

#[cfg(test)]
mod testes;
