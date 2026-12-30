//! Pontos de retomada: permitem ler do meio de um texto compactado.

use std::ops::Range;
use std::sync::Arc;

use super::fluxo::{Fluxo, Ponto};

/// Texto entre dois pontos. Um salto descompacta, no máximo, perto disto.
const PASSO: u64 = 8 << 20;
/// Em texto que quase não comprime, limita o que um salto baixa pela rede.
const PASSO_COMPACTADO: u64 = 1 << 20;
const LIMITE: usize = 8 << 20;

/// Em ordem, com limite total de memória.
pub(crate) struct Pontos {
    limite: usize,
    passo: u64,
    passo_compactado: u64,
    /// Nunca vazia: o primeiro é o início do pacote.
    lista: Vec<Arc<Ponto>>,
    bytes: usize,
}

impl Pontos {
    pub fn novos(faixa: &Range<u64>) -> Self {
        Self::com_passo(faixa, LIMITE, PASSO, PASSO_COMPACTADO)
    }

    pub fn com_passo(faixa: &Range<u64>, limite: usize, passo: u64, passo_compactado: u64) -> Self {
        let inicio = Ponto::inicio(faixa);
        Self {
            limite,
            passo,
            passo_compactado,
            bytes: inicio.bytes(),
            lista: vec![Arc::new(inicio)],
        }
    }

    /// Já está na hora de um ponto? Se sim, a leitura deve parar na próxima fronteira de bloco.
    pub fn quer(&self, f: &Fluxo) -> bool {
        self.lista.last().is_none_or(|p| {
            f.posicao() >= p.fora + self.passo
                || f.dentro() >= p.dentro.saturating_add(self.passo_compactado)
        })
    }

    /// Guarda a posição atual, se for hora e der para retomar dela.
    pub fn aproveitar(&mut self, f: &Fluxo) {
        if !self.quer(f) {
            return;
        }
        // Sem fronteira por muito tempo, vale guardar o estado completo, que ocupa mais.
        let demorou = |p: &Arc<Ponto>| {
            f.posicao() >= p.fora + 2 * self.passo
                || f.dentro()
                    >= p.dentro
                        .saturating_add(self.passo_compactado.saturating_mul(2))
        };
        let completo = self.lista.last().is_some_and(demorou);
        if let Some(p) = f.ponto(completo) {
            self.bytes += p.bytes();
            self.lista.push(Arc::new(p));
            while self.bytes > self.limite && self.lista.len() > 1 {
                self.desbastar();
            }
        }
    }

    /// Descarta um ponto sim, outro não. O primeiro sempre fica.
    fn desbastar(&mut self) {
        let mut i = 0;
        self.lista.retain(|_| {
            i += 1;
            i % 2 == 1
        });
        self.bytes = self.lista.iter().map(|p| p.bytes()).sum();
        self.passo *= 2;
        self.passo_compactado = self.passo_compactado.saturating_mul(2);
    }

    /// O último ponto em `posicao` ou antes.
    pub fn antes_de(&self, posicao: u64) -> Arc<Ponto> {
        let n = self.lista.partition_point(|p| p.fora <= posicao);
        self.lista[n.saturating_sub(1)].clone()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub fn quantos(&self) -> usize {
        self.lista.len()
    }
}
