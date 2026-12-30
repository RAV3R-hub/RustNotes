//! Acha no arquivo a parte que um período pode ter, sem ler o resto.
//!
//! Vale para logs em ordem. As linhas quase simultâneas podem trocar de lugar dentro da
//! `TOLERANCIA`: se uma linha é mais antiga que o começo do período além dela, tudo antes dessa
//! linha também fica fora do período. O mesmo vale, ao contrário, para o fim.

use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::cabecalho::{Comeco, Data};
use crate::criterio::Registro;
use crate::encoding::newline_ends;
use crate::varredura::{ALCANCE, Datas, TOLERANCIA, Varredura, sem_quebra};

/// Quanto se lê de cada vez para achar uma data.
const JANELA: usize = 8 << 10;
/// A procura para quando falta menos que isto.
const PRECISAO: u64 = 64 << 10;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Procura {
    Achou(Trecho),
    /// As datas olhadas não estão em ordem.
    Desordem,
    FusoMuda,
    SemDatas,
    Interrompida,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Trecho {
    /// Fora daqui, nenhuma linha está no período.
    pub faixa: Range<u64>,
    /// As datas olhadas do fim da faixa em diante.
    pub depois: Option<Datas>,
}

type Ponto = (u64, Data);

/// Olha `pontos` lugares do arquivo e depois procura os dois extremos do período.
pub(crate) fn procurar(
    v: &Varredura,
    registro: &Registro,
    pontos: u64,
    parar: &AtomicBool,
) -> io::Result<Procura> {
    let Range { start, end } = v.conteudo;
    let mut vistos: Vec<Ponto> = Vec::new();
    for i in 0..pontos {
        if parar.load(Ordering::Relaxed) {
            return Ok(Procura::Interrompida);
        }
        let em = start + (u128::from(end - start) * u128::from(i) / u128::from(pontos)) as u64;
        // Uma linha longa pode ser a resposta de vários pontos.
        if vistos.last().is_none_or(|(p, _)| *p < em) {
            vistos.extend(data_a_partir(v, registro, em, end)?);
        }
    }
    if vistos.is_empty() {
        return Ok(Procura::SemDatas);
    }
    let antes = |d: &Data| registro.de.is_some_and(|t| d.instante < t - TOLERANCIA);
    let depois = |d: &Data| registro.ate.is_some_and(|t| d.instante > t + TOLERANCIA);
    let mut faixa = v.conteudo.clone();
    let mut novos = Vec::new();

    // Entre `faixa.start`, que é antes do período, e `ate`, que não é.
    if let Some((p, _)) = vistos.iter().rfind(|(_, d)| antes(d)) {
        faixa.start = *p;
        let seguinte = vistos.iter().find(|(q, _)| q > p);
        let mut ate = seguinte.map_or(end, |(q, _)| *q);
        while ate - faixa.start > PRECISAO {
            if parar.load(Ordering::Relaxed) {
                return Ok(Procura::Interrompida);
            }
            let meio = faixa.start + (ate - faixa.start) / 2;
            match data_a_partir(v, registro, meio, ate)? {
                Some(ponto) => {
                    novos.push(ponto);
                    if antes(&ponto.1) {
                        faixa.start = ponto.0;
                    } else {
                        ate = meio;
                    }
                }
                None => ate = meio,
            }
        }
    }
    // Entre `de`, que não é depois do período, e `faixa.end`, que é.
    if let Some((p, _)) = vistos.iter().find(|(_, d)| depois(d)) {
        faixa.end = *p;
        let anterior = vistos.iter().rfind(|(q, _)| q < p);
        let mut de = anterior.map_or(start, |(q, _)| *q);
        let mut ate = *p;
        while ate - de > PRECISAO {
            if parar.load(Ordering::Relaxed) {
                return Ok(Procura::Interrompida);
            }
            let meio = de + (ate - de) / 2;
            match data_a_partir(v, registro, meio, ate)? {
                Some(ponto) => {
                    novos.push(ponto);
                    if depois(&ponto.1) {
                        faixa.end = ponto.0;
                        ate = meio;
                    } else {
                        de = ponto.0;
                    }
                }
                None => ate = meio,
            }
        }
    }

    vistos.append(&mut novos);
    vistos.sort_unstable_by_key(|(p, _)| *p);
    let juntar = |pontos: &[Ponto]| {
        let datas = pontos.iter().map(|(_, d)| Some(Datas::de(*d)));
        datas.fold(None, Datas::juntar)
    };
    let todas = juntar(&vistos);
    if todas.is_some_and(|d| d.fora_de_ordem) || faixa.start > faixa.end {
        return Ok(Procura::Desordem);
    }
    if todas.is_some_and(|d| d.fuso_muda) {
        return Ok(Procura::FusoMuda);
    }
    let fora = vistos.partition_point(|(p, _)| *p < faixa.end);
    Ok(Procura::Achou(Trecho {
        depois: juntar(&vistos[fora..]),
        faixa,
    }))
}

/// A primeira linha com data que começa em `[de, ate)`, até o `ALCANCE`.
pub(crate) fn data_a_partir(
    v: &Varredura,
    registro: &Registro,
    de: u64,
    ate: u64,
) -> io::Result<Option<Ponto>> {
    let inicio = v.conteudo.start;
    let de = de.max(inicio);
    let ate = ate.min(v.conteudo.end).min(de.saturating_add(ALCANCE));
    // A quebra anterior pode terminar exatamente em `de`.
    let base = de.saturating_sub(2).max(inicio);
    let mut buf = Vec::new();
    let mut alvo = JANELA;
    let mut proxima = de;
    if de >= ate {
        return Ok(None);
    }
    loop {
        v.completar(&mut buf, base, alvo)?;
        let lido_ate = base + buf.len() as u64;
        let acabou = lido_ate >= v.conteudo.end;
        let mut inicios: Vec<u64> = newline_ends(&buf, base, v.enc)
            .filter(|q| *q >= proxima && *q < ate)
            .collect();
        if proxima == inicio && inicios.first() != Some(&inicio) {
            inicios.insert(0, inicio);
        }
        for p in inicios {
            let linha = &buf[(p - base) as usize..];
            let fim = newline_ends(linha, p, v.enc).next();
            // O começo de uma linha cortada só serve se for maior que qualquer cabeçalho.
            if fim.is_none() && !acabou && linha.len() < JANELA / 2 {
                proxima = p;
                break;
            }
            let fim = fim.map_or(linha.len(), |q| (q - p) as usize);
            let comeco = Comeco::novo(sem_quebra(&linha[..fim], v.enc), v.enc);
            if let Some((data, _)) = comeco.data(registro.formato) {
                return Ok(Some((p, data)));
            }
            proxima = p + 1;
        }
        if acabou || lido_ate >= ate.saturating_add(JANELA as u64) {
            return Ok(None);
        }
        alvo = buf.len() * 2;
    }
}

#[cfg(test)]
mod testes;
