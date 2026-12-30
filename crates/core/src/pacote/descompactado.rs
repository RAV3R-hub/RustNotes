//! O texto de dentro de um pacote, lido como se fosse um arquivo comum.
//!
//! Uma passagem descompacta tudo em sequência, sem guardar o texto, e deixa pontos de retomada.
//! Quem lê retoma do ponto anterior mais próximo. Só existe o que a passagem já alcançou.

use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};

use super::extracao::AndamentoDaExtracao;
use super::fluxo::{Fluxo, Metodo, e_do_pacote};
use super::pontos::Pontos;
use crate::contagem::travar;
use crate::fio::{self, Fio};
use crate::index::LineIndex;
use crate::source::ByteSource;

/// Quanto do pacote ler, no máximo, para ter o começo do texto.
const ENTRADA_DA_AMOSTRA: u64 = 1 << 20;

/// O que os leitores e a passagem compartilham.
struct Texto {
    faixa: Range<u64>,
    metodo: Metodo,
    pontos: Mutex<Pontos>,
    /// Quanto do texto a passagem já alcançou.
    feito: AtomicU64,
}

/// Um leitor, com a sua posição e o seu acesso ao arquivo.
pub(crate) struct Descompactado {
    texto: Arc<Texto>,
    entrada: Arc<dyn ByteSource>,
    cursor: Mutex<Option<Fluxo>>,
}

impl ByteSource for Descompactado {
    fn len(&self) -> io::Result<u64> {
        Ok(self.texto.feito.load(Ordering::Acquire))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let falta = self.len()?.saturating_sub(offset);
        let n = usize::try_from(falta).unwrap_or(usize::MAX).min(buf.len());
        if n == 0 {
            return Ok(0);
        }
        let t = &*self.texto;
        let ponto = travar(&t.pontos).antes_de(offset);
        let mut cursor = travar(&self.cursor);
        // Continuar de onde parou só vale a pena se o ponto não estiver mais perto, no texto ou,
        // depois de um trecho sem texto, no pacote.
        let serve = |f: &Fluxo| {
            f.posicao() - f.trecho().len() as u64 <= offset
                && ponto.fora <= f.posicao()
                && ponto.dentro <= f.dentro()
        };
        let mut f = match cursor.take().filter(serve) {
            Some(f) => f,
            None => Fluxo::retomar(self.entrada.clone(), t.faixa.clone(), t.metodo, &ponto)?,
        };
        let mut lidos = 0;
        while lidos < n {
            let falta = f.posicao().saturating_sub(offset + lidos as u64) as usize;
            if falta > 0 {
                let trecho = f.trecho();
                let resto = &trecho[trecho.len() - falta..];
                let k = falta.min(n - lidos);
                buf[lidos..lidos + k].copy_from_slice(&resto[..k]);
                lidos += k;
            } else if !f.proximo(false)? || (f.trecho().is_empty() && lidos > 0) {
                // Em um trecho sem texto, a próxima leitura pode retomar de um ponto adiante.
                break;
            }
        }
        *cursor = Some(f);
        Ok(lidos)
    }
}

/// Recebe o texto à medida que ele sai, e `None` no fim.
pub(crate) type Ouvinte = Box<dyn FnMut(Option<&[u8]>) + Send>;

/// Como está a primeira passagem.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AndamentoDaPassagem {
    /// Do pacote, de 0.0 a 1.0.
    pub progresso: f32,
    /// Vai até o fim sem que ninguém precise pedir de novo.
    pub andando: bool,
    /// Há um pedido, até o fim ou não, que ainda não foi atendido.
    pub lendo: bool,
    pub terminou: bool,
    /// O arquivo do pacote não pôde ser lido. Dá para tentar de novo.
    pub erro: Option<String>,
    /// O pacote está incompleto ou danificado; o texto lido continua disponível.
    pub dano: Option<String>,
    /// O dano impediu de ler o resto.
    pub cortada: bool,
    /// O texto está sendo extraído para um temporário, como no `.7z`.
    pub extracao: Option<AndamentoDaExtracao>,
}

#[derive(Default)]
struct Estado {
    /// Até onde a passagem deve ir, em bytes do texto.
    alvo: u64,
    terminou: bool,
    erro: Option<String>,
    dano: Option<String>,
    cortada: bool,
}

struct Comum {
    texto: Arc<Texto>,
    estado: Mutex<Estado>,
    mudou: Condvar,
    parar: Arc<AtomicBool>,
    /// Posição no arquivo do pacote.
    dentro: AtomicU64,
    /// Numera as linhas junto com a passagem, para não descompactar tudo outra vez.
    indice: Mutex<Option<Arc<RwLock<LineIndex>>>>,
}

/// Falha assim que alguém pede para parar, mesmo no meio de um trecho sem fim.
struct Interrompivel {
    fonte: Arc<dyn ByteSource>,
    parar: Arc<AtomicBool>,
}

impl ByteSource for Interrompivel {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if self.parar.load(Ordering::Relaxed) {
            return Err(io::Error::other("interrompido"));
        }
        self.fonte.read_at(offset, buf)
    }
}

/// Dona da thread; ao ser descartada, cancela e aguarda.
pub(crate) struct Passagem {
    comum: Arc<Comum>,
    /// O começo do texto, até `iniciar`.
    preparo: Mutex<Option<(Fluxo, Vec<u8>)>>,
    thread: Mutex<Option<Fio>>,
}

/// O que ler, e o que o pacote declara sobre isso.
#[derive(Clone)]
pub(crate) struct Alvo {
    pub faixa: Range<u64>,
    pub metodo: Metodo,
    /// Conferência e tamanho declarados fora do texto, como no `.zip`.
    pub esperado: Option<(u32, u64)>,
}

impl Passagem {
    /// Descompacta já os primeiros `amostra` bytes, e o resto só depois de `iniciar`.
    ///
    /// Só falha se não houver nada para mostrar.
    pub fn preparar(entrada: Arc<dyn ByteSource>, alvo: &Alvo, amostra: usize) -> io::Result<Self> {
        Self::com_pontos(entrada, alvo, amostra, Pontos::novos(&alvo.faixa))
    }

    fn com_pontos(
        entrada: Arc<dyn ByteSource>,
        alvo: &Alvo,
        amostra: usize,
        pontos: Pontos,
    ) -> io::Result<Self> {
        let parar = Arc::new(AtomicBool::new(false));
        let entrada = Arc::new(Interrompivel {
            fonte: entrada,
            parar: parar.clone(),
        });
        let comum = Arc::new(Comum {
            dentro: AtomicU64::new(alvo.faixa.start),
            texto: Arc::new(Texto {
                faixa: alvo.faixa.clone(),
                metodo: alvo.metodo,
                pontos: Mutex::new(pontos),
                feito: AtomicU64::new(0),
            }),
            estado: Mutex::default(),
            mudou: Condvar::new(),
            parar,
            indice: Mutex::new(None),
        });
        let fluxo = Fluxo::novo(entrada, alvo.faixa.clone(), alvo.metodo);
        let mut fluxo = fluxo.conferindo(alvo.esperado);
        let mut inicio = Vec::new();
        // Um pacote pode ter muito conteúdo que não vira texto, e quem abre está esperando.
        let limite = alvo.faixa.start.saturating_add(ENTRADA_DA_AMOSTRA);
        while inicio.len() < amostra && fluxo.dentro() < limite {
            match comum.passo(&mut fluxo) {
                Ok(true) => inicio.extend_from_slice(fluxo.trecho()),
                Ok(false) => break,
                Err(e) if inicio.is_empty() => return Err(e),
                Err(e) => {
                    comum.falhou(&e);
                    break;
                }
            }
        }
        Ok(Self {
            comum,
            preparo: Mutex::new(Some((fluxo, inicio))),
            thread: Mutex::default(),
        })
    }

    /// Um leitor independente do mesmo texto.
    pub fn leitor(&self, entrada: Arc<dyn ByteSource>) -> Descompactado {
        Descompactado {
            texto: self.comum.texto.clone(),
            entrada,
            cursor: Mutex::new(None),
        }
    }

    /// O começo do texto, até `iniciar`.
    pub fn amostra(&self) -> Vec<u8> {
        let preparo = travar(&self.preparo);
        preparo.as_ref().map(|p| p.1.clone()).unwrap_or_default()
    }

    /// Continua em segundo plano, se já houver um pedido, e numera as linhas em `indice`.
    /// `inicio` é o tamanho do BOM.
    pub fn iniciar(
        &self,
        indice: Option<Arc<RwLock<LineIndex>>>,
        inicio: u64,
        mut ouvinte: Option<Ouvinte>,
    ) {
        let Some((mut fluxo, amostra)) = travar(&self.preparo).take() else {
            return;
        };
        if let Some(o) = &mut ouvinte {
            o(Some(&amostra));
        }
        *travar(&self.comum.indice) = indice;
        let depois_do_bom = amostra.get(inicio as usize..).unwrap_or_default();
        self.comum.numerar(depois_do_bom);
        if self.andamento().terminou {
            self.comum.fechar_indice();
            if let Some(o) = &mut ouvinte {
                o(None);
            }
            return;
        }
        let comum = self.comum.clone();
        let executar = move || comum.executar(&mut fluxo, ouvinte);
        *travar(&self.thread) = Some(fio::iniciar(executar));
    }

    /// Pede o texto até `ate`, ou mais, se já houver um pedido maior.
    pub fn pedir(&self, ate: u64) {
        let mut e = travar(&self.comum.estado);
        e.erro = None;
        e.alvo = e.alvo.max(ate);
        self.comum.mudou.notify_one();
    }

    pub fn pausar(&self) {
        travar(&self.comum.estado).alvo = 0;
    }

    /// Até onde ir, em bytes do texto. Zero se está pausada.
    pub fn pedido(&self) -> u64 {
        travar(&self.comum.estado).alvo
    }

    /// Quem numera as linhas passa a ser outro.
    pub fn soltar_indice(&self) {
        *travar(&self.comum.indice) = None;
    }

    pub fn feito(&self) -> u64 {
        self.comum.texto.feito.load(Ordering::Acquire)
    }

    pub fn andamento(&self) -> AndamentoDaPassagem {
        let e = travar(&self.comum.estado);
        let faixa = &self.comum.texto.faixa;
        let total = (faixa.end - faixa.start).max(1);
        let feito = self.comum.dentro.load(Ordering::Relaxed) - faixa.start;
        AndamentoDaPassagem {
            progresso: if e.terminou {
                1.0
            } else {
                (feito as f64 / total as f64) as f32
            },
            andando: !e.terminou && e.alvo == u64::MAX,
            lendo: !e.terminou && e.alvo > self.feito(),
            terminou: e.terminou,
            erro: e.erro.clone(),
            dano: e.dano.clone(),
            cortada: e.cortada,
            extracao: None,
        }
    }
}

impl Drop for Passagem {
    fn drop(&mut self) {
        self.comum.parar.store(true, Ordering::Relaxed);
        drop(travar(&self.comum.estado)); // quem ia começar a esperar já está esperando
        self.comum.mudou.notify_one();
        if let Some(t) = travar(&self.thread).take() {
            t.esperar();
        }
    }
}

impl Comum {
    fn executar(&self, fluxo: &mut Fluxo, mut ouvinte: Option<Ouvinte>) {
        while self.esperar_pedido() {
            match self.passo(fluxo) {
                Ok(true) => {
                    self.numerar(fluxo.trecho());
                    if let Some(o) = &mut ouvinte {
                        o(Some(fluxo.trecho()));
                    }
                }
                Ok(false) => break,
                Err(_) if self.parar.load(Ordering::Relaxed) => return,
                Err(e) => self.falhou(&e),
            }
            if travar(&self.estado).terminou {
                break;
            }
        }
        if travar(&self.estado).terminou {
            self.fechar_indice();
            if let Some(o) = &mut ouvinte {
                o(None);
            }
        }
    }

    /// `false` encerra a thread.
    fn esperar_pedido(&self) -> bool {
        let mut e = travar(&self.estado);
        while !self.parar.load(Ordering::Relaxed) {
            if e.alvo > self.texto.feito.load(Ordering::Relaxed) {
                return true;
            }
            e = self.mudou.wait(e).unwrap_or_else(PoisonError::into_inner);
        }
        false
    }

    /// Descompacta mais um trecho. `false` é o fim.
    fn passo(&self, fluxo: &mut Fluxo) -> io::Result<bool> {
        let quer = travar(&self.texto.pontos).quer(fluxo);
        let mais = fluxo.proximo(quer)?;
        if quer {
            travar(&self.texto.pontos).aproveitar(fluxo);
        }
        self.dentro.store(fluxo.dentro(), Ordering::Relaxed);
        self.texto.feito.store(fluxo.posicao(), Ordering::Release);
        if !mais {
            let mut e = travar(&self.estado);
            e.terminou = true;
            e.dano = fluxo.dano().map(Into::into);
        }
        Ok(mais)
    }

    fn falhou(&self, erro: &io::Error) {
        let mut e = travar(&self.estado);
        if e_do_pacote(erro) {
            e.terminou = true;
            e.dano = Some(erro.to_string());
            e.cortada = true;
        } else {
            e.erro = Some(erro.to_string());
            e.alvo = 0;
        }
    }

    fn numerar(&self, trecho: &[u8]) {
        if let Some(i) = &*travar(&self.indice) {
            i.write()
                .unwrap_or_else(PoisonError::into_inner)
                .feed(trecho);
        }
    }

    fn fechar_indice(&self) {
        if let Some(i) = &*travar(&self.indice) {
            i.write().unwrap_or_else(PoisonError::into_inner).finish();
        }
    }
}

#[cfg(test)]
mod testes;
