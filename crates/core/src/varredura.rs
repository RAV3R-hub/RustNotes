//! Percorre as linhas de um arquivo em sequência, com memória limitada.

use std::io;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::cabecalho::{Comeco, Data};
use crate::consulta::Padrao;
use crate::criterio::Registro;
use crate::encoding::{TextEncoding, newline_ends};
use crate::source::ByteSource;

/// Linhas maiores que isto são examinadas em partes.
const JANELA: usize = 1 << 20;
const JANELA_MINIMA: usize = 64 << 10;
/// Repetição entre as partes de uma linha longa, para não perder um termo na divisa.
const SOBREPOSICAO: usize = 64 << 10;
/// Uma linha sem cabeçalho segue a última que tem um, se ela começa até esta distância antes.
pub(crate) const ALCANCE: u64 = 1 << 20;
/// Mais que os bytes de um cabeçalho em UTF-16. Par, como os outros.
const CABECALHO: u64 = 4 << 10;
/// Linhas quase simultâneas de várias threads podem trocar de ordem dentro disto.
pub(crate) const TOLERANCIA: i64 = 2000;

pub struct Varredura<'a> {
    pub fonte: &'a dyn ByteSource,
    pub enc: TextEncoding,
    /// A linha precisa corresponder a todos.
    pub padroes: &'a [&'a Padrao],
    /// O cabeçalho da linha, ou o que ela segue, precisa ter isto.
    pub registro: Option<&'a Registro>,
    /// As linhas que começam nestas faixas, em ordem, ficam de fora sem serem lidas.
    pub pulos: &'a [Range<u64>],
    /// A partir de onde as datas entram em `Fim::datas`.
    pub datas_de: u64,
    /// Do fim do BOM ao fim do arquivo.
    pub conteudo: Range<u64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Fim {
    pub interrompida: bool,
    /// Início da última linha do arquivo, se ela ainda não tem quebra. Só é informado quando a
    /// linha começa no intervalo examinado.
    pub incompleta: Option<u64>,
    /// As datas vistas, se há um `registro`.
    pub datas: Option<Datas>,
}

/// As datas de um trecho, para saber se elas estão em ordem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Datas {
    menor: i64,
    maior: i64,
    fuso: Option<i16>,
    /// Uma data veio depois de outra que é maior que ela além da tolerância.
    pub fora_de_ordem: bool,
    pub fuso_muda: bool,
}

impl Datas {
    pub fn de(d: Data) -> Self {
        Self {
            menor: d.instante,
            maior: d.instante,
            fuso: d.fuso,
            fora_de_ordem: false,
            fuso_muda: false,
        }
    }

    pub fn maior(&self) -> i64 {
        self.maior
    }

    /// Junta as datas de um trecho que vem depois deste.
    pub fn seguidas_de(self, depois: Self) -> Self {
        let mudou = self.fuso.zip(depois.fuso).is_some_and(|(a, b)| a != b);
        Self {
            menor: self.menor.min(depois.menor),
            maior: self.maior.max(depois.maior),
            fuso: depois.fuso.or(self.fuso),
            fora_de_ordem: self.fora_de_ordem
                || depois.fora_de_ordem
                || self.maior - depois.menor > TOLERANCIA,
            fuso_muda: self.fuso_muda || depois.fuso_muda || mudou,
        }
    }

    pub fn juntar(antes: Option<Self>, depois: Option<Self>) -> Option<Self> {
        match (antes, depois) {
            (Some(a), Some(b)) => Some(a.seguidas_de(b)),
            (a, b) => a.or(b),
        }
    }
}

/// O último cabeçalho visto, que vale para as linhas seguintes que não têm um.
#[derive(Default)]
struct Heranca {
    /// Onde ele começa e se tem o que o `registro` pede.
    ultimo: Option<(u64, bool)>,
    /// O que vem antes do trecho já foi procurado.
    procurou: bool,
    datas: Option<Datas>,
}

/// Linha maior que a janela, examinada em partes.
struct Longa {
    inicio: u64,
    /// O cabeçalho serve.
    serve: bool,
    /// Quais termos já apareceram.
    achados: Vec<bool>,
}

impl Longa {
    fn examinar(&mut self, padroes: &[&Padrao], parte: &[u8]) {
        for (achado, p) in self.achados.iter_mut().zip(padroes) {
            *achado = *achado || p.casa(parte);
        }
    }

    fn completa(&self) -> bool {
        self.serve && self.achados.iter().all(|a| *a)
    }
}

/// O que `[de, ate)` tem fora de `pulos`.
pub(crate) fn sem_pulos(de: u64, ate: u64, pulos: &[Range<u64>]) -> Vec<Range<u64>> {
    let mut saida = Vec::new();
    let mut de = de;
    for p in pulos {
        if de < p.start.min(ate) {
            saida.push(de..p.start.min(ate));
        }
        de = de.max(p.end);
    }
    if de < ate {
        saida.push(de..ate);
    }
    saida
}

impl Varredura<'_> {
    /// Informa o início de cada linha encontrada entre as que começam em `[de, ate)`.
    pub fn linhas(
        &self,
        de: u64,
        ate: u64,
        parar: &AtomicBool,
        achou: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> io::Result<Fim> {
        let mut fim = Fim::default();
        let mut parou = false;
        for r in sem_pulos(de, ate, self.pulos) {
            // O que está em um pulo não foi visto, e ninguém pode herdar o que veio antes dele.
            let mut heranca = Heranca::default();
            let mut achou = |p| {
                let r = achou(p);
                parou = r.is_break();
                r
            };
            let f = self.trecho(r.start, r.end, parar, &mut heranca, &mut achou)?;
            fim = Fim {
                datas: Datas::juntar(fim.datas, heranca.datas),
                ..f
            };
            if fim.interrompida || parou {
                break;
            }
        }
        Ok(fim)
    }

    /// Como `linhas`, sem nenhum pulo no meio. As datas ficam em `heranca`.
    fn trecho(
        &self,
        de: u64,
        ate: u64,
        parar: &AtomicBool,
        heranca: &mut Heranca,
        achou: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> io::Result<Fim> {
        let fim = self.conteudo.end;
        let ate = ate.min(fim);
        let interrompida = || Fim {
            interrompida: true,
            ..Fim::default()
        };
        let Some(mut base) = self.primeiro_inicio(de, ate, parar)? else {
            return Ok(if parar.load(Ordering::Relaxed) {
                interrompida()
            } else {
                Fim::default()
            });
        };
        let tamanho = |base: u64| {
            let falta = usize::try_from(ate.saturating_sub(base)).unwrap_or(JANELA);
            falta.clamp(JANELA_MINIMA, JANELA)
        };
        let mut alvo = tamanho(base);
        let mut buf = Vec::with_capacity(alvo);
        let mut longa: Option<Longa> = None;
        while longa.is_some() || base < ate {
            if parar.load(Ordering::Relaxed) {
                return Ok(interrompida());
            }
            self.completar(&mut buf, base, alvo)?;
            let acabou = base + buf.len() as u64 >= fim;
            let ultima = self.ultima_quebra(&buf);
            if ultima.is_none() && !acabou {
                if buf.len() < JANELA {
                    alvo = JANELA;
                    continue;
                }
                let mut l = match longa.take() {
                    Some(l) => l,
                    None => Longa {
                        inicio: base,
                        serve: self.serve(base, &buf, heranca)?,
                        achados: vec![false; self.padroes.len()],
                    },
                };
                l.examinar(self.padroes, &buf);
                longa = Some(l);
                let fica = buf.len() - SOBREPOSICAO;
                buf.drain(..fica);
                base += fica as u64;
                continue;
            }
            let uteis = match ultima {
                Some(q) if !acabou => q,
                _ => buf.len(),
            };
            let regiao = &buf[..uteis];
            let mut inicio = 0;
            let mut incompleta = ultima.map_or(base, |q| base + q as u64);
            if let Some(mut l) = longa.take() {
                let quebra = newline_ends(regiao, 0, self.enc).next();
                inicio = quebra.map_or(regiao.len(), |q| q as usize);
                l.examinar(self.padroes, sem_quebra(&regiao[..inicio], self.enc));
                if l.completa() && achou(l.inicio).is_break() {
                    return Ok(Fim::default());
                }
                if quebra.is_none() {
                    incompleta = l.inicio;
                }
            }
            let r = self.inteiras(regiao, inicio, base, ate, heranca, achou)?;
            if r.is_break() {
                return Ok(Fim::default());
            }
            if acabou {
                let vale = incompleta < ate && ultima != Some(buf.len());
                return Ok(Fim {
                    incompleta: vale.then_some(incompleta),
                    ..Fim::default()
                });
            }
            buf.drain(..uteis);
            base += uteis as u64;
            alvo = tamanho(base).max(buf.len());
        }
        Ok(Fim::default())
    }

    /// Linhas completas de `regiao`, a partir de `i`.
    fn inteiras(
        &self,
        regiao: &[u8],
        mut i: usize,
        base: u64,
        ate: u64,
        heranca: &mut Heranca,
        achou: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> io::Result<ControlFlow<()>> {
        if self.registro.is_some() {
            return self.uma_a_uma(regiao, i, base, ate, heranca, achou);
        }
        let Some((primeiro, outros)) = self.padroes.split_first() else {
            return Ok(ControlFlow::Continue(()));
        };
        let compativel = match self.enc {
            TextEncoding::Utf8 => true,
            TextEncoding::Windows1252 => regiao.is_ascii(),
            _ => false,
        };
        if !compativel || primeiro.so_por_linha {
            return self.uma_a_uma(regiao, i, base, ate, heranca, achou);
        }
        // Procurar na região inteira pula de uma vez as linhas sem o termo.
        while i < regiao.len() {
            let Some(m) = primeiro.achar(regiao, i).filter(|m| m.start < regiao.len()) else {
                break;
            };
            let inicio = memchr::memrchr(b'\n', &regiao[i..m.start]).map_or(i, |q| i + q + 1);
            let pos = base + inicio as u64;
            if pos >= ate {
                break;
            }
            let quebra = memchr::memchr(b'\n', &regiao[m.start..]);
            let seguinte = quebra.map_or(regiao.len(), |q| m.start + q + 1);
            let linha = sem_quebra(&regiao[inicio..seguinte], self.enc);
            // Uma ocorrência que inclui a quebra não vale; a linha ainda pode ter outra.
            let vale = m.end <= inicio + linha.len() || primeiro.casa(linha);
            if vale && outros.iter().all(|p| p.casa(linha)) && achou(pos).is_break() {
                return Ok(ControlFlow::Break(()));
            }
            i = seguinte;
        }
        Ok(ControlFlow::Continue(()))
    }

    fn uma_a_uma(
        &self,
        regiao: &[u8],
        i: usize,
        base: u64,
        ate: u64,
        heranca: &mut Heranca,
        achou: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> io::Result<ControlFlow<()>> {
        let fins = newline_ends(&regiao[i..], 0, self.enc).map(|q| i + q as usize);
        let mut inicio = i;
        for fim in fins.chain([regiao.len()]) {
            if inicio == fim {
                continue;
            }
            let pos = base + inicio as u64;
            if pos >= ate {
                break;
            }
            let linha = sem_quebra(&regiao[inicio..fim], self.enc);
            if self.serve(pos, linha, heranca)?
                && self.padroes.iter().all(|p| p.casa(linha))
                && achou(pos).is_break()
            {
                return Ok(ControlFlow::Break(()));
            }
            inicio = fim;
        }
        Ok(ControlFlow::Continue(()))
    }

    /// O cabeçalho da linha em `pos`, ou o que ela segue, tem o que `registro` pede?
    fn serve(&self, pos: u64, linha: &[u8], heranca: &mut Heranca) -> io::Result<bool> {
        let Some(registro) = self.registro else {
            return Ok(true);
        };
        if let Some((data, serve)) = registro.examinar(&Comeco::novo(linha, self.enc)) {
            // Sem período, a ordem das datas não muda o resultado.
            if pos >= self.datas_de && registro.tem_periodo() {
                heranca.datas = Datas::juntar(heranca.datas, Some(Datas::de(data)));
            }
            heranca.ultimo = Some((pos, serve));
            heranca.procurou = true;
            return Ok(serve);
        }
        if !heranca.procurou {
            let ler = |linha: &[u8]| Some(registro.examinar(&Comeco::novo(linha, self.enc))?.1);
            heranca.ultimo = self.ultima_linha_com(pos, ler)?;
            heranca.procurou = true;
        }
        let perto = heranca.ultimo.filter(|(onde, _)| pos - onde <= ALCANCE);
        Ok(perto.is_some_and(|(_, serve)| serve))
    }

    /// A última linha antes de `pos` em que `ler` acha algo, até o `ALCANCE`. `ler` só recebe o
    /// começo da linha. `pos` é o início de uma linha ou o fim do conteúdo.
    pub(crate) fn ultima_linha_com<T>(
        &self,
        pos: u64,
        ler: impl Fn(&[u8]) -> Option<T>,
    ) -> io::Result<Option<(u64, T)>> {
        let inicio = self.conteudo.start;
        let limite = pos.saturating_sub(ALCANCE).max(inicio);
        let mut ate = pos;
        while ate > limite {
            let de = ate.saturating_sub(JANELA_MINIMA as u64).max(limite);
            // A quebra que termina em `de` está nos bytes anteriores.
            let base = de.saturating_sub(2).max(inicio);
            let mut buf = Vec::new();
            self.completar(&mut buf, base, ((ate + CABECALHO).min(pos) - base) as usize)?;
            let mut inicios: Vec<u64> = newline_ends(&buf, base, self.enc)
                .filter(|q| *q >= de && *q < ate)
                .collect();
            if de == inicio && inicios.first() != Some(&inicio) {
                inicios.insert(0, inicio);
            }
            for p in inicios.into_iter().rev() {
                let linha = &buf[(p - base) as usize..];
                let fim = newline_ends(linha, p, self.enc).next();
                let fim = fim.map_or(linha.len(), |q| (q - p) as usize);
                if let Some(t) = ler(sem_quebra(&linha[..fim], self.enc)) {
                    return Ok(Some((p, t)));
                }
            }
            ate = de;
        }
        Ok(None)
    }

    /// Primeiro início de linha em `[de, ate)`.
    fn primeiro_inicio(&self, de: u64, ate: u64, parar: &AtomicBool) -> io::Result<Option<u64>> {
        let inicio = self.conteudo.start;
        if de <= inicio {
            return Ok((inicio < ate).then_some(inicio));
        }
        // A quebra anterior pode terminar exatamente em `de`.
        let mut base = if self.enc.is_utf16() {
            (de - 1) / 2 * 2
        } else {
            de - 1
        };
        let mut buf = Vec::new();
        while base < ate && !parar.load(Ordering::Relaxed) {
            self.completar(&mut buf, base, JANELA_MINIMA)?;
            if let Some(q) = newline_ends(&buf, base, self.enc).find(|q| *q >= de) {
                return Ok((q < ate).then_some(q));
            }
            base += buf.len() as u64;
            buf.clear();
        }
        Ok(None)
    }

    /// Lê até `buf` ter `alvo` bytes ou o conteúdo acabar.
    pub(crate) fn completar(&self, buf: &mut Vec<u8>, base: u64, alvo: usize) -> io::Result<()> {
        let falta = self.conteudo.end - base;
        let alvo = alvo.min(usize::try_from(falta).unwrap_or(alvo));
        let mut lidos = buf.len();
        if lidos >= alvo {
            return Ok(());
        }
        buf.reserve_exact(alvo - lidos);
        buf.resize(alvo, 0);
        while lidos < alvo {
            match self.fonte.read_at(base + lidos as u64, &mut buf[lidos..])? {
                0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "o arquivo ficou menor durante a leitura",
                    ));
                }
                n => lidos += n,
            }
        }
        Ok(())
    }

    fn ultima_quebra(&self, buf: &[u8]) -> Option<usize> {
        if self.enc.is_utf16() {
            newline_ends(buf, 0, self.enc).last().map(|q| q as usize)
        } else {
            memchr::memrchr(b'\n', buf).map(|q| q + 1)
        }
    }
}

/// A linha sem a quebra final (`\n` ou `\r\n`).
pub(crate) fn sem_quebra(linha: &[u8], enc: TextEncoding) -> &[u8] {
    let (lf, cr): (&[u8], &[u8]) = match enc {
        TextEncoding::Utf16Le => (b"\n\0", b"\r\0"),
        TextEncoding::Utf16Be => (b"\0\n", b"\0\r"),
        _ => (b"\n", b"\r"),
    };
    match linha.strip_suffix(lf) {
        Some(l) => l.strip_suffix(cr).unwrap_or(l),
        None => linha,
    }
}

#[cfg(test)]
mod testes;
