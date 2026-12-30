//! Extração de um arquivo do `.7z`: o texto pode ser lido enquanto o temporário cresce.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use super::descompactado::AndamentoDaPassagem;
use super::fila::Fila;
use super::fluxo::e_do_pacote;
use super::sete::{Exigido, Parte, Sete};
use super::temporario::{Local, Temporario};
use crate::contagem::travar;
use crate::document::Acessos;
use crate::fio::{self, Fio};
use crate::source::{ByteSource, FileSource};
use crate::vez::{DeFundo, Vez};

/// Espaço que continua livre no disco depois da extração.
pub(super) const FOLGA_NO_DISCO: u64 = 1 << 30;
/// Com menos que isto, a extração para. Fica abaixo da folga porque outros programas também
/// gravam.
const MINIMO_NO_DISCO: u64 = FOLGA_NO_DISCO / 2;
/// De quantos em quantos bytes conferir o espaço.
const INTERVALO_DO_ESPACO: u64 = 16 << 20;

/// O que mostrar durante uma extração.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AndamentoDaExtracao {
    /// Do arquivo escolhido, como o pacote declara.
    pub tamanho: u64,
    /// Tamanho dos arquivos que precisam ser descompactados antes dele.
    pub anteriores: u64,
    /// Quanto dos anteriores já passou, de 0.0 a 1.0.
    pub feito_dos_anteriores: f32,
    /// Outra extração precisa terminar antes.
    pub na_fila: bool,
}

#[derive(Default)]
struct Estado {
    terminou: bool,
    /// O pacote não pôde ser lido. A extração espera até alguém pedir de novo.
    erro: Option<String>,
    dano: Option<String>,
}

struct Comum {
    estado: Mutex<Estado>,
    mudou: Condvar,
    parar: AtomicBool,
    feito: Arc<AtomicU64>,
    feito_dos_anteriores: AtomicU64,
    fila: Arc<Fila>,
    na_fila: AtomicBool,
    com_a_vez: AtomicBool,
}

/// Dona da thread; ao ser descartada, cancela e aguarda. O temporário some junto com os leitores.
pub(crate) struct Extracao {
    comum: Arc<Comum>,
    exigido: Exigido,
    entrada: Arc<DeFundo>,
    pub tela: Arc<dyn ByteSource>,
    pub fundo: Arc<dyn ByteSource>,
    /// Quanto esperar pelo começo do texto.
    pub espera: Duration,
    thread: Mutex<Option<Fio>>,
}

impl Extracao {
    pub(super) fn iniciar(
        a: &Acessos,
        sete: Arc<Sete>,
        i: usize,
        exigido: Exigido,
        local: Local,
    ) -> io::Result<Self> {
        let nao_criou = |e| io::Error::other(format!("não foi possível criar o temporário: {e}"));
        let mut temporario = Temporario::criar(&local.pasta).map_err(nao_criou)?;
        let comum = Arc::new(Comum {
            estado: Mutex::default(),
            mudou: Condvar::new(),
            parar: AtomicBool::new(false),
            feito: Arc::default(),
            feito_dos_anteriores: AtomicU64::new(0),
            fila: local.fila.clone(),
            // Só deixa de esperar quando a thread conseguir a vez.
            na_fila: AtomicBool::new(local.fila.ocupada()),
            com_a_vez: AtomicBool::new(false),
        });
        let leitor = || -> io::Result<Arc<dyn ByteSource>> {
            Ok(Arc::new(Extraido {
                arquivo: temporario.leitor().map_err(nao_criou)?,
                feito: comum.feito.clone(),
            }))
        };
        let (tela, fundo) = (leitor()?, leitor()?);
        let entrada = DeFundo::novo(a.mais_um(), Arc::default(), a.rede);
        let entrada = Arc::new(entrada);
        let fonte = Arc::new(Insistente {
            fonte: entrada.clone(),
            comum: comum.clone(),
        });
        let espera = local.espera;
        let (c, memoria, tamanho) = (comum.clone(), exigido.memoria, exigido.tamanho);
        let executar = move || {
            if !c.entrar() {
                return c.acabou(Err(interrompido()));
            }
            // Desde a abertura, outra extração pode ter ocupado o espaço que havia.
            let precisa = tamanho.saturating_add(FOLGA_NO_DISCO);
            if local.livre().is_ok_and(|livre| livre < precisa) {
                c.sair();
                return c.acabou(Err(io::ErrorKind::StorageFull.into()));
            }
            let mut gravar = Gravador {
                comum: &c,
                local: &local,
                temporario: &mut temporario,
                ate_conferir: 0,
            };
            let r = sete.extrair(i, fonte, memoria, &mut |p| gravar.receber(p));
            c.sair();
            c.acabou(r);
        };
        Ok(Self {
            thread: Mutex::new(Some(fio::iniciar(executar))),
            comum,
            exigido,
            entrada,
            tela,
            fundo,
            espera,
        })
    }

    /// Passa a ceder o disco a outra tela.
    pub fn trocar_vez(&self, vez: Arc<Vez>) {
        self.entrada.trocar_vez(vez);
    }

    pub fn ocultar(&self, sim: bool) {
        self.entrada.ocultar(sim);
    }

    pub fn na_fila(&self) -> bool {
        self.comum.na_fila.load(Ordering::Relaxed)
    }

    pub fn feito(&self) -> u64 {
        self.comum.feito.load(Ordering::Acquire)
    }

    /// Tenta de novo, se a leitura do pacote falhou.
    pub fn continuar(&self) {
        if travar(&self.comum.estado).erro.take().is_some() {
            self.comum.mudou.notify_all();
        }
    }

    pub fn andamento(&self) -> AndamentoDaPassagem {
        let e = travar(&self.comum.estado);
        let fracao = |feito: u64, total: u64| (feito as f64 / total.max(1) as f64) as f32;
        let anteriores = self.comum.feito_dos_anteriores.load(Ordering::Relaxed);
        let andando = !e.terminou && e.erro.is_none();
        AndamentoDaPassagem {
            progresso: if e.terminou {
                1.0
            } else {
                fracao(self.feito(), self.exigido.tamanho)
            },
            andando,
            lendo: andando,
            terminou: e.terminou,
            erro: e.erro.clone(),
            cortada: e.dano.is_some(),
            dano: e.dano.clone(),
            extracao: Some(AndamentoDaExtracao {
                tamanho: self.exigido.tamanho,
                anteriores: self.exigido.anteriores,
                feito_dos_anteriores: fracao(anteriores, self.exigido.anteriores),
                na_fila: self.na_fila(),
            }),
        }
    }
}

impl Drop for Extracao {
    fn drop(&mut self) {
        self.comum.parar.store(true, Ordering::Relaxed);
        drop(travar(&self.comum.estado)); // quem ia começar a esperar já está esperando
        self.comum.mudou.notify_all();
        self.entrada.encerrar();
        if let Some(t) = travar(&self.thread).take() {
            t.esperar();
        }
    }
}

fn interrompido() -> io::Error {
    io::Error::other("interrompido")
}

impl Comum {
    /// Espera as outras extrações. Devolve `false` se foi cancelada antes.
    fn entrar(&self) -> bool {
        let parar = || self.parar.load(Ordering::Relaxed);
        let entrou = self.fila.entrar(parar, || {
            self.na_fila.store(true, Ordering::Relaxed);
        });
        self.com_a_vez.store(entrou, Ordering::Relaxed);
        self.na_fila.store(false, Ordering::Relaxed);
        entrou
    }

    /// Pode ser chamada mesmo sem a vez.
    fn sair(&self) {
        if self.com_a_vez.swap(false, Ordering::Relaxed) {
            self.fila.sair();
        }
    }

    fn acabou(&self, r: io::Result<()>) {
        let mut e = travar(&self.estado);
        e.terminou = true;
        e.dano = r.err().map(|erro| match erro.kind() {
            _ if e_do_pacote(&erro) => erro.to_string(),
            io::ErrorKind::StorageFull => {
                "a descompactação parou para não encher o disco, que está sem espaço".into()
            }
            _ => format!("a descompactação parou: {erro}"),
        });
    }
}

/// Recebe o que sai da descompactação.
struct Gravador<'a> {
    comum: &'a Comum,
    local: &'a Local,
    temporario: &'a mut Temporario,
    ate_conferir: u64,
}

impl Gravador<'_> {
    fn receber(&mut self, parte: Parte<'_>) -> io::Result<()> {
        if self.comum.parar.load(Ordering::Relaxed) {
            return Err(interrompido());
        }
        let texto = match parte {
            Parte::Anterior(n) => {
                let feito = &self.comum.feito_dos_anteriores;
                feito.fetch_add(n, Ordering::Relaxed);
                return Ok(());
            }
            Parte::Texto(t) => t,
        };
        let n = texto.len() as u64;
        if self.ate_conferir < n {
            // Se não der para saber, a própria gravação falha quando o disco encher.
            if self
                .local
                .livre()
                .is_ok_and(|livre| livre < MINIMO_NO_DISCO)
            {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.ate_conferir = INTERVALO_DO_ESPACO;
        }
        self.ate_conferir = self.ate_conferir.saturating_sub(n);
        self.temporario.gravar(texto)?;
        self.comum.feito.fetch_add(n, Ordering::Release);
        Ok(())
    }
}

/// O arquivo do pacote. Uma falha de leitura espera alguém pedir de novo, porque recomeçar a
/// extração custaria caro.
struct Insistente {
    fonte: Arc<DeFundo>,
    comum: Arc<Comum>,
}

impl ByteSource for Insistente {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let parar = || self.comum.parar.load(Ordering::Relaxed);
        while !parar() {
            let erro = match self.fonte.read_at(offset, buf) {
                Ok(n) => return Ok(n),
                Err(e) => e.to_string(),
            };
            // Até alguém pedir de novo, outra extração pode passar na frente.
            self.comum.sair();
            let mut e = travar(&self.comum.estado);
            e.erro = Some(erro);
            while e.erro.is_some() && !parar() {
                e = self
                    .comum
                    .mudou
                    .wait(e)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            drop(e);
            if !self.comum.entrar() {
                break;
            }
        }
        Err(interrompido())
    }
}

/// O temporário até onde já foi gravado.
struct Extraido {
    arquivo: FileSource,
    feito: Arc<AtomicU64>,
}

impl ByteSource for Extraido {
    fn len(&self) -> io::Result<u64> {
        Ok(self.feito.load(Ordering::Acquire))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let falta = self.len()?.saturating_sub(offset);
        let n = usize::try_from(falta).unwrap_or(usize::MAX).min(buf.len());
        if n == 0 {
            return Ok(0);
        }
        self.arquivo.read_at(offset, &mut buf[..n])
    }
}
