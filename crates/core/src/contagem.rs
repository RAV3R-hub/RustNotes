//! Quantas linhas correspondem em cada bloco do arquivo.
//!
//! Guardar a posição de cada linha encontrada ocuparia 800 MB com 100 milhões de resultados.
//! Aqui, cada bloco guarda só o total acumulado; para achar uma linha, o bloco dela é examinado
//! de novo. A memória depende do tamanho do arquivo, com limite, e não dos resultados.

use std::io;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::varredura::Varredura;

const BLOCO: u64 = 64 << 10;
/// 4 MB. Acima disso, os blocos são unidos de dois em dois.
const LIMITE_DE_BLOCOS: usize = 512 << 10;

#[derive(Clone)]
pub struct Contagem {
    /// Linhas encontradas até o fim de cada bloco.
    acumulado: Vec<u64>,
    bloco: u64,
    limite: usize,
    examinado: u64,
}

impl Default for Contagem {
    fn default() -> Self {
        Self::new()
    }
}

impl Contagem {
    pub fn new() -> Self {
        Self::com_limite(LIMITE_DE_BLOCOS)
    }

    fn com_limite(limite: usize) -> Self {
        Self {
            acumulado: Vec::new(),
            bloco: BLOCO,
            limite,
            examinado: 0,
        }
    }

    /// Uma linha encontrada. As posições chegam em ordem.
    pub fn registrar(&mut self, posicao: u64) {
        self.alcancar(posicao);
        if let Some(n) = self.acumulado.last_mut() {
            *n += 1;
        }
        self.examinado = self.examinado.max(posicao + 1);
    }

    /// Tudo antes de `ate` já foi examinado.
    pub fn avancar(&mut self, ate: u64) {
        if ate > self.examinado {
            self.alcancar(ate - 1);
            self.examinado = ate;
        }
    }

    /// Garante que existe o bloco de `posicao`.
    fn alcancar(&mut self, posicao: u64) {
        while posicao / self.bloco >= self.limite as u64 {
            let n = self.acumulado.len();
            for i in 0..n.div_ceil(2) {
                self.acumulado[i] = self.acumulado[(2 * i + 1).min(n - 1)];
            }
            self.acumulado.truncate(n.div_ceil(2));
            self.bloco *= 2;
        }
        let precisa = (posicao / self.bloco) as usize + 1;
        if precisa > self.acumulado.len() {
            let total = self.total();
            let n = self.acumulado.len();
            if precisa > self.acumulado.capacity() {
                // O crescimento automático poderia reservar mais que o limite.
                let novo = precisa.max(2 * n).min(self.limite);
                self.acumulado.reserve_exact(novo - n);
            }
            self.acumulado.resize(precisa, total);
        }
    }

    /// Descarta do bloco de `posicao` em diante e devolve de onde examinar de novo.
    pub fn voltar(&mut self, posicao: u64) -> u64 {
        let i = posicao / self.bloco;
        self.acumulado.truncate(i as usize);
        self.examinado = self.examinado.min(i * self.bloco);
        self.examinado
    }

    pub fn total(&self) -> u64 {
        self.acumulado.last().copied().unwrap_or(0)
    }

    pub fn examinado_ate(&self) -> u64 {
        self.examinado
    }

    /// Bloco da linha encontrada número `n` e o número da primeira linha desse bloco.
    pub fn bloco_da(&self, n: u64) -> Option<(Range<u64>, u64)> {
        let i = self.acumulado.partition_point(|total| *total <= n);
        (i < self.acumulado.len()).then(|| self.bloco_numero(i))
    }

    /// Bloco que contém `posicao` e quantas linhas foram encontradas antes dele.
    pub fn bloco_em(&self, posicao: u64) -> (Range<u64>, u64) {
        self.bloco_numero((posicao / self.bloco) as usize)
    }

    fn bloco_numero(&self, i: usize) -> (Range<u64>, u64) {
        let inicio = i as u64 * self.bloco;
        let antes = match i.checked_sub(1) {
            Some(a) => self.acumulado.get(a).copied().unwrap_or(self.total()),
            None => 0,
        };
        (inicio..(inicio + self.bloco).min(self.examinado), antes)
    }

    /// O próximo trecho, de até `maximo` bytes, que pode ter linhas encontradas a partir de `de`.
    /// O que não foi examinado pode ter.
    pub(crate) fn com_resultados(&self, de: u64, maximo: u64) -> Range<u64> {
        let tem = |i: usize| {
            let antes = i.checked_sub(1).map_or(0, |a| self.acumulado[a]);
            self.acumulado[i] > antes
        };
        let examinados = (self.examinado / self.bloco) as usize;
        let examinados = examinados.min(self.acumulado.len());
        let mut i = (de / self.bloco) as usize;
        while i < examinados && !tem(i) {
            i += 1;
        }
        let de = de.max(i as u64 * self.bloco);
        let limite = de.saturating_add(maximo);
        while i < examinados && tem(i) && i as u64 * self.bloco < limite {
            i += 1;
        }
        let vazio = i < examinados && !tem(i);
        let ate = if vazio { i as u64 * self.bloco } else { limite };
        de..ate.min(limite)
    }

    pub fn memory_bytes(&self) -> usize {
        self.acumulado.capacity() * size_of::<u64>()
    }
}

pub(crate) fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Posições das linhas encontradas `[primeira, primeira + n)`.
///
/// A contagem só fica travada para consultar cada bloco, nunca durante a leitura do disco.
pub fn posicoes(
    v: &Varredura,
    contagem: &Mutex<Contagem>,
    primeira: u64,
    n: usize,
) -> io::Result<Vec<u64>> {
    let mut saida = Vec::new();
    let nunca = AtomicBool::new(false);
    while saida.len() < n {
        let proxima = primeira + saida.len() as u64;
        let Some((bloco, antes)) = travar(contagem).bloco_da(proxima) else {
            break;
        };
        let achadas = saida.len();
        let mut numero = antes;
        v.linhas(bloco.start, bloco.end, &nunca, &mut |p| {
            if numero >= proxima {
                saida.push(p);
            }
            numero += 1;
            if saida.len() < n {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })?;
        if saida.len() == achadas {
            break; // o arquivo mudou depois da contagem
        }
    }
    Ok(saida)
}

/// Quantas linhas encontradas começam antes de `offset`; `None` se ainda não foi examinado.
pub fn numero_em(
    v: &Varredura,
    contagem: &Mutex<Contagem>,
    offset: u64,
) -> io::Result<Option<u64>> {
    let (bloco, antes) = {
        let c = travar(contagem);
        if offset > c.examinado_ate() {
            return Ok(None);
        }
        c.bloco_em(offset)
    };
    let mut numero = antes;
    let nunca = AtomicBool::new(false);
    v.linhas(bloco.start, offset, &nunca, &mut |_| {
        numero += 1;
        ControlFlow::Continue(())
    })?;
    Ok(Some(numero))
}

#[cfg(test)]
mod testes;
