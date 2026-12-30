//! Últimos blocos lidos de um pacote da rede.
//!
//! A passagem, a tela e as varreduras leem quase o mesmo lugar do pacote. Sem isto, cada uma
//! baixaria os mesmos bytes de novo.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

use crate::contagem::travar;
use crate::source::ByteSource;

const BLOCO: usize = 256 << 10;
const QUANTOS: usize = 8;

type Bloco = (u64, Arc<Vec<u8>>);

#[derive(Default)]
pub(crate) struct Recentes(Mutex<VecDeque<Bloco>>);

impl Recentes {
    fn achar(&self, inicio: u64) -> Option<Arc<Vec<u8>>> {
        let blocos = travar(&self.0);
        let achado = blocos.iter().find(|b| b.0 == inicio);
        achado.map(|b| b.1.clone())
    }

    fn guardar(&self, inicio: u64, bloco: Arc<Vec<u8>>) {
        let mut blocos = travar(&self.0);
        blocos.retain(|b| b.0 != inicio);
        if blocos.len() >= QUANTOS {
            blocos.pop_front();
        }
        blocos.push_back((inicio, bloco));
    }
}

/// Cada leitor tem o seu acesso ao arquivo; os blocos são de todos.
pub(crate) struct ComRecentes {
    pub fonte: Arc<dyn ByteSource>,
    pub recentes: Arc<Recentes>,
}

impl ComRecentes {
    fn baixar(&self, inicio: u64) -> io::Result<Arc<Vec<u8>>> {
        let mut b = vec![0; BLOCO];
        let mut lidos = 0;
        while lidos < BLOCO {
            match self.fonte.read_at(inicio + lidos as u64, &mut b[lidos..])? {
                0 => break,
                n => lidos += n,
            }
        }
        b.resize(lidos, 0);
        let b = Arc::new(b);
        self.recentes.guardar(inicio, b.clone());
        Ok(b)
    }
}

impl ByteSource for ComRecentes {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let desloca = (offset % BLOCO as u64) as usize;
        let inicio = offset - desloca as u64;
        let bloco = match self.recentes.achar(inicio) {
            Some(b) => b,
            None => self.baixar(inicio)?,
        };
        let resto = bloco.get(desloca..).unwrap_or_default();
        let n = resto.len().min(buf.len());
        buf[..n].copy_from_slice(&resto[..n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Contada(MemSource, AtomicU64);
    impl ByteSource for Contada {
        fn len(&self) -> io::Result<u64> {
            self.0.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read_at(offset, buf)?;
            self.1.fetch_add(n as u64, Ordering::Relaxed);
            Ok(n)
        }
    }

    #[test]
    fn dois_leitores_baixam_uma_vez_so() {
        let dados: Vec<u8> = (0..1_000_000u32).map(|i| (i / 7) as u8).collect();
        let fonte = Arc::new(Contada(MemSource(dados.clone()), AtomicU64::new(0)));
        let recentes = Arc::<Recentes>::default();
        for _ in 0..2 {
            let leitor = ComRecentes {
                fonte: fonte.clone(),
                recentes: recentes.clone(),
            };
            let mut lido = Vec::new();
            let mut buf = [0; 70_000];
            loop {
                match leitor.read_at(lido.len() as u64, &mut buf).unwrap() {
                    0 => break,
                    n => lido.extend_from_slice(&buf[..n]),
                }
            }
            assert!(lido == dados);
        }
        assert_eq!(fonte.1.load(Ordering::Relaxed), dados.len() as u64);
    }
}
