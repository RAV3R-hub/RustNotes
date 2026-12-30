//! Lista de um pacote que só fica pronta depois de percorrê-lo, como a de um `.tar`.

use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use super::fluxo::{danificado, incompleto};
use super::tar::{Achado, Cabecalhos};
use super::{Entrada, MAXIMO_DE_ENTRADAS};
use crate::contagem::travar;
use crate::fio::{self, Fio};
use crate::source::ByteSource;
use crate::vez::{DeFundo, Vez};

const JANELA_MINIMA: usize = 4 << 10;
const JANELA_MAXIMA: usize = 64 << 10;

/// Como está a leitura da lista.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AndamentoDaLista {
    pub completa: bool,
    /// Do pacote, de 0.0 a 1.0.
    pub progresso: f32,
    /// Vai até o fim sem que ninguém precise pedir.
    pub andando: bool,
    /// O arquivo do pacote não pôde ser lido. Dá para tentar de novo.
    pub erro: Option<String>,
    /// A lista para antes do fim do pacote ou algum conteúdo não confere.
    pub dano: Option<String>,
}

#[derive(Default)]
struct Estado {
    completa: bool,
    dano: Option<String>,
}

/// As entradas encontradas até agora. Só cresce, então a posição de cada uma não muda.
#[derive(Default)]
pub(super) struct Listagem {
    pub entradas: Arc<RwLock<Vec<Entrada>>>,
    /// Onde está o conteúdo de cada entrada.
    faixas: Mutex<Vec<Range<u64>>>,
    estado: Mutex<Estado>,
}

impl Listagem {
    pub fn pronta(entradas: Vec<Entrada>) -> Self {
        Self {
            entradas: Arc::new(RwLock::new(entradas)),
            faixas: Mutex::default(),
            estado: Mutex::new(Estado {
                completa: true,
                dano: None,
            }),
        }
    }

    pub fn faixa(&self, i: usize) -> Option<Range<u64>> {
        travar(&self.faixas).get(i).cloned()
    }

    pub fn andamento(&self) -> AndamentoDaLista {
        let e = travar(&self.estado);
        AndamentoDaLista {
            completa: e.completa,
            progresso: if e.completa { 1.0 } else { 0.0 },
            dano: e.dano.clone(),
            ..Default::default()
        }
    }

    /// `false` se não cabem mais entradas.
    fn incluir(&self, (entrada, faixa): Achado) -> bool {
        let mut faixas = travar(&self.faixas);
        if faixas.len() == MAXIMO_DE_ENTRADAS {
            return false;
        }
        // Primeiro a faixa: quem vê a entrada já pode abri-la.
        faixas.push(faixa);
        let entradas = self.entradas.write();
        entradas
            .unwrap_or_else(PoisonError::into_inner)
            .push(entrada);
        true
    }

    fn terminar(&self, dano: Option<String>) {
        let mut e = travar(&self.estado);
        e.completa = true;
        e.dano = dano;
    }
}

/// Junta os cabeçalhos de um `.tar` que chega em pedaços.
pub(super) struct Catador {
    cabecalhos: Cabecalhos,
    /// O que já chegou do trecho que os cabeçalhos querem.
    buf: Vec<u8>,
    /// Posição do próximo pedaço.
    pos: u64,
    lista: Arc<Listagem>,
}

impl Catador {
    pub fn novo(lista: Arc<Listagem>) -> Self {
        Self {
            cabecalhos: Cabecalhos::novos(),
            buf: Vec::new(),
            pos: 0,
            lista,
        }
    }

    /// O próximo pedaço do pacote. Devolve quantos trechos completou.
    pub fn trecho(&mut self, t: &[u8]) -> usize {
        let fim = self.pos + t.len() as u64;
        let mut completos = 0;
        while let Some(q) = self.cabecalhos.quer() {
            let onde = q.onde + self.buf.len() as u64;
            if onde >= fim {
                break;
            }
            let i = (onde - self.pos) as usize;
            let k = (q.n - self.buf.len()).min(t.len() - i);
            self.buf.extend_from_slice(&t[i..i + k]);
            if self.buf.len() == q.n {
                completos += 1;
                self.interpretar();
            }
        }
        self.pos = fim;
        completos
    }

    fn interpretar(&mut self) {
        let achado = self.cabecalhos.receber(&self.buf);
        self.buf.clear();
        let cabe = match achado {
            Ok(None) => true,
            Ok(Some(a)) => self.lista.incluir(a),
            Err(()) => return self.lista.terminar(Some(danificado().to_string())),
        };
        if !cabe {
            self.cabecalhos.parar();
            let aviso = "o pacote tem arquivos demais, e a lista mostra só uma parte";
            return self.lista.terminar(Some(aviso.into()));
        }
        if self.cabecalhos.quer().is_none() {
            self.lista.terminar(None);
        }
    }

    /// O pacote acabou em `fim`. Alguns programas não gravam o fim da lista.
    pub fn acabou(&mut self, fim: u64) {
        if let Some(q) = self.cabecalhos.quer() {
            let inteiro = self.buf.is_empty() && q.onde == fim;
            let dano = (!inteiro).then(|| incompleto().to_string());
            self.cabecalhos.parar();
            self.lista.terminar(dano);
        }
    }

    /// Onde está o próximo trecho que interessa.
    fn proximo(&self) -> Option<u64> {
        let q = self.cabecalhos.quer()?;
        Some(q.onde + self.buf.len() as u64)
    }
}

#[derive(Default)]
struct Situacao {
    pos: u64,
    andando: bool,
    erro: Option<String>,
}

struct Comum {
    fonte: DeFundo,
    catador: Mutex<Catador>,
    situacao: Mutex<Situacao>,
    parar: AtomicBool,
}

/// Percorre um `.tar` sem compressão, pulando os conteúdos. Ao ser descartado, para e aguarda.
pub(super) struct Percurso {
    comum: Arc<Comum>,
    thread: Mutex<Option<Fio>>,
}

impl Percurso {
    pub fn novo(fonte: DeFundo, lista: Arc<Listagem>) -> Self {
        let p = Self {
            comum: Arc::new(Comum {
                fonte,
                catador: Mutex::new(Catador::novo(lista)),
                situacao: Mutex::default(),
                parar: AtomicBool::new(false),
            }),
            thread: Mutex::default(),
        };
        p.continuar();
        p
    }

    pub fn trocar_vez(&self, vez: Arc<Vez>) {
        self.comum.fonte.trocar_vez(vez);
    }

    pub fn ocultar(&self, sim: bool) {
        self.comum.fonte.ocultar(sim);
    }

    pub fn continuar(&self) {
        let mut thread = travar(&self.thread);
        if travar(&self.comum.situacao).andando {
            return;
        }
        if let Some(t) = thread.take() {
            t.esperar();
        }
        self.comum.parar.store(false, Ordering::Relaxed);
        let mut s = travar(&self.comum.situacao);
        s.andando = true;
        s.erro = None;
        let comum = self.comum.clone();
        *thread = Some(fio::iniciar(move || {
            let r = comum.percorrer();
            let mut s = travar(&comum.situacao);
            s.andando = false;
            s.erro = r.err().map(|e| e.to_string());
        }));
    }

    pub fn pausar(&self) {
        self.comum.parar.store(true, Ordering::Relaxed);
        if let Some(t) = travar(&self.thread).take() {
            t.esperar();
        }
    }

    /// Sem dizer se a lista está completa.
    pub fn andamento(&self) -> AndamentoDaLista {
        let s = travar(&self.comum.situacao);
        let total = self.comum.fonte.len().unwrap_or(0).max(1);
        AndamentoDaLista {
            progresso: (s.pos as f64 / total as f64) as f32,
            andando: s.andando,
            erro: s.erro.clone(),
            ..Default::default()
        }
    }
}

impl Drop for Percurso {
    fn drop(&mut self) {
        self.comum.fonte.encerrar();
        self.pausar();
    }
}

impl Comum {
    fn percorrer(&self) -> io::Result<()> {
        let mut catador = travar(&self.catador);
        let fim = self.fonte.len()?;
        let mut janela = JANELA_MINIMA;
        let mut buf = vec![0; JANELA_MAXIMA];
        while !self.parar.load(Ordering::Relaxed) {
            let Some(onde) = catador.proximo() else {
                return Ok(());
            };
            travar(&self.situacao).pos = onde;
            let n = match onde < fim {
                true => self.fonte.read_at(onde, &mut buf[..janela])?,
                false => 0,
            };
            if n == 0 {
                catador.acabou(fim);
                return Ok(());
            }
            catador.pos = onde;
            // Arquivos pequenos ficam juntos: uma leitura maior pega vários cabeçalhos.
            janela = match catador.trecho(&buf[..n]) {
                0 | 1 => (janela / 2).max(JANELA_MINIMA),
                _ => (janela * 2).min(JANELA_MAXIMA),
            };
        }
        Ok(())
    }
}
