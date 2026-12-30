//! Um passo do filtro, com a leitura em sequência e o exame das linhas em várias threads.
//!
//! Conferir o cabeçalho de cada linha custa mais que ler de um SSD. Ler ao mesmo tempo de vários
//! lugares, porém, seria muito mais lento em um HD: por isso só o exame é dividido.

use std::io;
use std::ops::{ControlFlow, Range};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;

use crate::criterio::Filtragem;
use crate::encoding::TextEncoding;
use crate::fio;
use crate::source::ByteSource;
use crate::varredura::{Datas, Fim};

const PARTES: u64 = 4;
/// Quanto ler antes de conferir se é para parar.
const LEITURA: usize = 1 << 20;

/// Os bytes já lidos a partir de `base`. O resto vem da fonte.
pub(crate) struct Adiantada {
    pub base: u64,
    pub bytes: Vec<u8>,
    fonte: Arc<dyn ByteSource>,
}

impl ByteSource for Adiantada {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let pos = offset.checked_sub(self.base).map(|p| p as usize);
        match pos.and_then(|p| self.bytes.get(p..)) {
            Some(b) if !b.is_empty() => {
                let n = b.len().min(buf.len());
                buf[..n].copy_from_slice(&b[..n]);
                Ok(n)
            }
            _ => self.fonte.read_at(offset, buf),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Passo {
    pub achados: Vec<u64>,
    /// Pode ser antes do que foi pedido, se `limite` linhas foram achadas.
    pub ate: u64,
    pub fim: Fim,
}

/// O que cada parte precisa saber.
#[derive(Clone)]
pub(crate) struct Exame {
    pub filtragem: Filtragem,
    pub fonte: Arc<dyn ByteSource>,
    pub enc: TextEncoding,
    pub conteudo: Range<u64>,
    pub datas_de: u64,
    pub limite: usize,
}

impl Exame {
    /// As linhas que começam em `[de, ate)`.
    pub fn examinar(&self, de: u64, ate: u64, parar: &AtomicBool) -> io::Result<Passo> {
        let mut achados = Vec::new();
        let conteudo = self.conteudo.clone();
        let filtragem = &self.filtragem;
        let fim = filtragem.varrer(&*self.fonte, self.enc, conteudo, self.datas_de, |v| {
            v.linhas(de, ate, parar, &mut |p| {
                achados.push(p);
                if achados.len() < self.limite {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            })
        })?;
        let cheio = achados.last().filter(|_| achados.len() >= self.limite);
        let ate = cheio.map_or(ate, |p| p + 1);
        Ok(Passo { achados, ate, fim })
    }

    /// O mesmo resultado de `examinar`, a não ser por poder parar antes de `ate`.
    pub fn em_partes(&self, de: u64, ate: u64, parar: &AtomicBool) -> io::Result<Passo> {
        let Some(lidos) = self.adiantar(de, ate, parar)? else {
            let fim = Fim {
                interrompida: true,
                ..Fim::default()
            };
            let achados = Vec::new();
            return Ok(Passo { achados, ate, fim });
        };
        self.com_fonte(lidos).dividir(de, ate)
    }

    pub fn com_fonte(&self, fonte: Arc<dyn ByteSource>) -> Self {
        Self {
            fonte,
            ..self.clone()
        }
    }

    /// Lê em sequência o que o exame de `[de, ate)` precisa. `None` se alguém pediu para parar.
    pub fn adiantar(
        &self,
        de: u64,
        ate: u64,
        parar: &AtomicBool,
    ) -> io::Result<Option<Arc<Adiantada>>> {
        // A quebra anterior pode terminar exatamente em `de`.
        let base = de.saturating_sub(2).max(self.conteudo.start);
        let tamanho = ate.min(self.conteudo.end).saturating_sub(base) as usize;
        let mut bytes = vec![0; tamanho];
        let mut lidos = 0;
        while lidos < tamanho {
            if parar.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let janela = lidos..(lidos + LEITURA).min(tamanho);
            match self
                .fonte
                .read_at(base + lidos as u64, &mut bytes[janela])?
            {
                0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "o arquivo ficou menor durante a leitura",
                    ));
                }
                n => lidos += n,
            }
        }
        let fonte = self.fonte.clone();
        Ok(Some(Arc::new(Adiantada { base, bytes, fonte })))
    }

    /// Examina em várias threads. Só vale a pena com uma fonte rápida.
    pub fn dividir(&self, de: u64, ate: u64) -> io::Result<Passo> {
        let parte = (ate - de).div_ceil(PARTES).max(1);
        let corte = |i: u64| (de + i * parte).min(ate);
        // Cada parte é pequena: não precisa ser interrompida.
        let nunca = || AtomicBool::new(false);
        let outras: Vec<_> = (1..PARTES)
            .map(|i| {
                let (envia, recebe) = channel();
                let (exame, de, ate) = (self.clone(), corte(i), corte(i + 1));
                fio::iniciar(move || {
                    // Quem espera pode ter desistido, por causa de um erro em outra parte.
                    let _ = envia.send(exame.examinar(de, ate, &nunca()));
                });
                recebe
            })
            .collect();
        let mut tudo = self.examinar(corte(0), corte(1), &nunca())?;
        for recebe in outras {
            if tudo.achados.len() >= self.limite {
                break;
            }
            let falhou = |_| io::Error::other("o exame de uma parte do arquivo falhou");
            let p = recebe.recv().map_err(falhou)??;
            tudo.achados.extend(p.achados);
            tudo.ate = p.ate;
            tudo.fim = Fim {
                interrompida: false,
                incompleta: p.fim.incompleta.or(tudo.fim.incompleta),
                datas: Datas::juntar(tudo.fim.datas, p.fim.datas),
            };
        }
        Ok(tudo)
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::cabecalho::Formato;
    use crate::criterio::{Campos, Criterios, Registro};
    use crate::logs_de_teste::{codificacao, codificar, em_ordem, inicio};
    use crate::source::MemSource;
    use proptest::prelude::*;

    fn exame(bytes: Vec<u8>, enc: TextEncoding, campos: Campos, limite: usize) -> Exame {
        let registro = Registro {
            formato: Formato::Iso,
            de: Some(inicio()),
            ate: None,
            campos,
        };
        Exame {
            conteudo: 0..bytes.len() as u64,
            fonte: Arc::new(MemSource(bytes)),
            filtragem: Filtragem {
                criterios: Criterios {
                    textos: Vec::new(),
                    registro: Some(Arc::new(registro)),
                },
                ..Default::default()
            },
            enc,
            datas_de: 0,
            limite,
        }
    }

    proptest! {
        #[test]
        fn dividir_nao_muda_o_resultado(
            texto in em_ordem(60, 5000),
            enc in codificacao(),
            sessao in prop::sample::select(vec!["", "AS-1", "AS-1, AS-2"]),
            faixa in (0.0f64..1.0, 0.0f64..1.0),
        ) {
            let bytes = codificar(&texto, enc);
            let n = bytes.len() as f64;
            let (a, b) = ((n * faixa.0) as u64, (n * faixa.1) as u64);
            let (de, ate) = (a.min(b), a.max(b));
            let campos = Campos::ler("", "", sessao).unwrap();
            let e = exame(bytes, enc, campos, usize::MAX);
            let nunca = AtomicBool::new(false);
            prop_assert_eq!(
                e.em_partes(de, ate, &nunca).unwrap(),
                e.examinar(de, ate, &nunca).unwrap()
            );
        }

        #[test]
        fn com_limite_nenhuma_linha_se_perde(texto in em_ordem(60, 5000), limite in 1usize..50) {
            let bytes = codificar(&texto, TextEncoding::Utf8);
            let n = bytes.len() as u64;
            let e = exame(bytes, TextEncoding::Utf8, Campos::default(), limite);
            let nunca = AtomicBool::new(false);
            let todas = Exame { limite: usize::MAX, ..e.clone() }.examinar(0, n, &nunca).unwrap();
            let (mut de, mut achados) = (0, Vec::new());
            while de < n {
                let p = e.em_partes(de, n, &nunca).unwrap();
                prop_assert!(p.ate > de);
                achados.extend(p.achados);
                de = p.ate;
            }
            prop_assert_eq!(achados, todas.achados);
        }
    }

    #[test]
    fn interromper_e_erro() {
        let e = exame(vec![b'\n'; 100], TextEncoding::Utf8, Campos::default(), 9);
        let p = e.em_partes(0, 100, &AtomicBool::new(true)).unwrap();
        assert!(p.fim.interrompida && p.achados.is_empty());
        // O arquivo ficou menor que o conteúdo conhecido.
        let menor = Exame {
            conteudo: 0..200,
            ..e
        };
        assert!(menor.em_partes(0, 200, &AtomicBool::new(false)).is_err());
    }
}
