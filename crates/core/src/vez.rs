//! Prioridade da tela sobre as varreduras, que disputam o mesmo disco ou a mesma conexão.
//!
//! As varreduras leem em partes pequenas e esperam enquanto a tela lê. Em uma rede lenta, é o
//! que evita que uma leitura longa segure a rolagem.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::contagem::travar;
use crate::diagnostico;
use crate::source::ByteSource;
#[cfg(not(test))]
use crate::turno::TURNO;
use crate::turno::{Quem, Turno};

const PARTE_MINIMA: usize = 64 << 10;
const PARTE_MAXIMA: usize = 1 << 20;
/// Na rede, o que já foi pedido ocupa a conexão mesmo que a tela precise dela.
const PARTE_MAXIMA_NA_REDE: usize = 256 << 10;
/// Uma parte que demora mais que isto atrasaria a tela.
const PARTE_LENTA: Duration = Duration::from_millis(500);
/// Abaixo disto, partes maiores compensam as idas e voltas.
const PARTE_RAPIDA: Duration = Duration::from_millis(250);
/// Depois de ler, a tela costuma pedir mais: a folga dura o mesmo que a leitura, até este limite.
const FOLGA_MAXIMA: Duration = Duration::from_millis(300);
/// Depois disto, a varredura lê uma parte mesmo que a tela não pare.
const ESPERA_MAXIMA: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Estado {
    lendo: usize,
    livre_em: Option<Instant>,
    /// A pessoa está rolando: as varreduras esperam até esta hora.
    pausa: Option<Instant>,
}

/// De quem é a vez de ler em um documento.
pub(crate) struct Vez {
    id: u64,
    estado: Mutex<Estado>,
    mudou: Condvar,
    encerrada: AtomicBool,
    /// O documento está em uma aba que não aparece.
    oculta: AtomicBool,
    /// O que é combinado com os outros documentos.
    turno: &'static Turno,
}

impl Default for Vez {
    fn default() -> Self {
        #[cfg(not(test))]
        let turno = &TURNO;
        #[cfg(test)]
        let turno = TURNO_DO_TESTE.with(|t| *t);
        Self::no_turno(turno)
    }
}

// O programa só tem um documento visível, mas os testes rodam juntos, cada um com o seu: em um
// turno comum, o oculto de um teste esperaria os visíveis de todos os outros.
#[cfg(test)]
thread_local! {
    static TURNO_DO_TESTE: &'static Turno = Box::leak(Box::new(Turno::novo()));
}

impl Vez {
    fn no_turno(turno: &'static Turno) -> Self {
        static IDS: AtomicU64 = AtomicU64::new(0);
        Self {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            estado: Mutex::default(),
            mudou: Condvar::new(),
            encerrada: AtomicBool::new(false),
            oculta: AtomicBool::new(false),
            turno,
        }
    }

    /// Devolve o que valia antes.
    pub fn ocultar(&self, sim: bool) -> bool {
        let antes = self.oculta.swap(sim, Ordering::Relaxed);
        if antes && !sim {
            self.turno.avisar();
        } else if sim {
            self.turno.acabar_a_pausa(self.id);
        }
        antes
    }

    fn da_tela<T>(&self, rede: bool, ler: impl FnOnce() -> T) -> T {
        // Os outros documentos só cedem a quem aparece.
        let visivel = !self.oculta.load(Ordering::Relaxed);
        if visivel {
            self.turno.tela_comecou(rede);
        }
        travar(&self.estado).lendo += 1;
        let inicio = Instant::now();
        let r = ler();
        let agora = Instant::now();
        let mut e = travar(&self.estado);
        e.lendo -= 1;
        let livre_em = agora + (agora - inicio).min(FOLGA_MAXIMA);
        e.livre_em = Some(livre_em);
        drop(e);
        self.mudou.notify_all();
        if visivel {
            self.turno.tela_terminou(rede, livre_em);
        }
        r
    }

    /// Segura as varreduras por `tempo`, a contar de agora. Vale para arquivos da rede.
    pub fn pausar(&self, tempo: Duration) {
        let ate = Instant::now() + tempo;
        travar(&self.estado).pausa = Some(ate);
        if !self.oculta.load(Ordering::Relaxed) {
            self.turno.pausar_na_rede(self.id, ate);
        }
    }

    pub fn pausada(&self) -> bool {
        travar(&self.estado)
            .pausa
            .is_some_and(|t| t > Instant::now())
    }

    /// Acaba com a pausa: alguém espera o resultado de uma varredura.
    pub fn liberar(&self) {
        travar(&self.estado).pausa = None;
        self.mudou.notify_all();
        self.turno.acabar_a_pausa(self.id);
    }

    /// Ninguém mais espera, para a thread poder terminar.
    pub fn encerrar(&self) {
        self.encerrada.store(true, Ordering::Relaxed);
        drop(travar(&self.estado)); // quem ia começar a esperar já está esperando
        self.mudou.notify_all();
        self.turno.acabar_a_pausa(self.id);
        self.turno.avisar();
    }

    /// Espera o fim da pausa e depois a tela terminar, no máximo por `limite`.
    fn ceder(&self, limite: Duration) {
        let mut desistir = Instant::now() + limite;
        let mut e = travar(&self.estado);
        loop {
            let agora = Instant::now();
            if self.encerrada.load(Ordering::Relaxed) {
                return;
            }
            if let Some(t) = e.pausa.filter(|t| *t > agora) {
                let r = self.mudou.wait_timeout(e, t - agora);
                e = r.unwrap_or_else(PoisonError::into_inner).0;
                desistir = Instant::now() + limite;
                continue;
            }
            let ate = match e.livre_em {
                _ if e.lendo > 0 => desistir,
                Some(t) => t.min(desistir),
                None => return,
            };
            if ate <= agora {
                return;
            }
            let r = self.mudou.wait_timeout(e, ate - agora);
            e = r.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// O arquivo visto pela tela: as leituras passam na frente.
pub(crate) struct DaTela {
    pub fonte: Arc<dyn ByteSource>,
    pub vez: Arc<Vez>,
    pub rede: bool,
}

impl ByteSource for DaTela {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let inicio = Instant::now();
        let n = self
            .vez
            .da_tela(self.rede, || self.fonte.read_at(offset, buf))?;
        diagnostico::anotar("tela", n as u64, Duration::ZERO, inicio.elapsed());
        Ok(n)
    }
}

/// O arquivo visto pelas varreduras: leituras em partes, que cedem a vez à tela.
pub(crate) struct DeFundo {
    fonte: Arc<dyn ByteSource>,
    vez: Mutex<Arc<Vez>>,
    parte: AtomicUsize,
    rede: bool,
    /// Quem usa vai embora: não adianta mais esperar a vez.
    encerrada: AtomicBool,
}

impl DeFundo {
    pub fn novo(fonte: Arc<dyn ByteSource>, vez: Arc<Vez>, rede: bool) -> Self {
        Self {
            fonte,
            vez: Mutex::new(vez),
            parte: AtomicUsize::new(PARTE_MINIMA),
            rede,
            encerrada: AtomicBool::new(false),
        }
    }

    pub fn ocultar(&self, sim: bool) {
        travar(&self.vez).ocultar(sim);
    }

    pub fn encerrar(&self) {
        self.encerrada.store(true, Ordering::Relaxed);
        travar(&self.vez).turno.avisar();
    }

    /// Passa a ceder a outra tela.
    pub fn trocar_vez(&self, vez: Arc<Vez>) {
        *travar(&self.vez) = vez;
    }
}

impl ByteSource for DeFundo {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let pedido = Instant::now();
        let vez = travar(&self.vez).clone();
        vez.ceder(ESPERA_MAXIMA);
        let quem = Quem {
            id: vez.id,
            oculto: &|| vez.oculta.load(Ordering::Relaxed),
            desistiu: &|| {
                self.encerrada.load(Ordering::Relaxed) || vez.encerrada.load(Ordering::Relaxed)
            },
        };
        let _lendo = vez.turno.entrar(&quem, self.rede);
        let espera = pedido.elapsed();
        let parte = self.parte.load(Ordering::Relaxed);
        let n = buf.len().min(parte);
        let inicio = Instant::now();
        let lidos = self.fonte.read_at(offset, &mut buf[..n])?;
        let maxima = if self.rede {
            PARTE_MAXIMA_NA_REDE
        } else {
            PARTE_MAXIMA
        };
        // Uma leitura menor que a parte não diz se uma maior seria rápida.
        let duracao = inicio.elapsed();
        diagnostico::leitura_de_fundo(lidos as u64, espera, duracao);
        if n == parte || duracao > PARTE_LENTA {
            let nova = proxima_parte(parte, duracao).min(maxima);
            self.parte.store(nova, Ordering::Relaxed);
        }
        Ok(lidos)
    }
}

fn proxima_parte(parte: usize, duracao: Duration) -> usize {
    if duracao > PARTE_LENTA {
        (parte / 2).max(PARTE_MINIMA)
    } else if duracao < PARTE_RAPIDA {
        (parte * 2).min(PARTE_MAXIMA)
    } else {
        parte
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;
    use std::sync::mpsc::channel;

    #[test]
    fn a_parte_se_ajusta_a_velocidade() {
        let ms = Duration::from_millis;
        assert_eq!(proxima_parte(PARTE_MINIMA, ms(1)), 2 * PARTE_MINIMA);
        assert_eq!(proxima_parte(PARTE_MAXIMA, ms(1)), PARTE_MAXIMA);
        assert_eq!(proxima_parte(PARTE_MAXIMA, ms(300)), PARTE_MAXIMA);
        assert_eq!(proxima_parte(PARTE_MAXIMA, ms(900)), PARTE_MAXIMA / 2);
        assert_eq!(proxima_parte(PARTE_MINIMA, ms(900)), PARTE_MINIMA);
    }

    #[test]
    fn a_varredura_espera_a_tela() {
        let vez = Arc::new(Vez::default());
        let fundo = DeFundo::novo(Arc::new(MemSource(vec![7; 10])), vez.clone(), false);
        let (leu, resultado) = channel();
        vez.da_tela(false, || {
            std::thread::spawn(move || leu.send(fundo.read_at(0, &mut [0; 10]).unwrap()));
            let cedo = resultado.recv_timeout(Duration::from_millis(100));
            assert!(cedo.is_err(), "não esperou a tela");
        });
        let n = resultado.recv_timeout(Duration::from_secs(10));
        assert_eq!(n, Ok(10));
    }

    #[test]
    fn a_varredura_nunca_para_de_vez() {
        let vez = Vez::default();
        // A tela não termina de ler, mas a espera acaba.
        vez.da_tela(false, || vez.ceder(Duration::from_millis(20)));
    }

    #[test]
    fn a_pausa_dura_ate_ser_liberada() {
        let vez = Arc::new(Vez::default());
        vez.pausar(Duration::from_secs(3600));
        for soltar in [Vez::liberar, Vez::encerrar] {
            vez.pausar(Duration::from_secs(3600));
            let (v, (passou, resultado)) = (vez.clone(), channel());
            std::thread::spawn(move || {
                v.ceder(Duration::ZERO);
                passou.send(())
            });
            let cedo = resultado.recv_timeout(Duration::from_millis(50));
            assert!(cedo.is_err(), "não respeitou a pausa");
            soltar(&vez);
            assert!(resultado.recv_timeout(Duration::from_secs(10)).is_ok());
        }
    }

    #[test]
    fn na_rede_as_partes_sao_menores() {
        let dados = Arc::new(MemSource(vec![7; 4 << 20]));
        let fundo = DeFundo::novo(dados, Arc::default(), true);
        let mut buf = vec![0; 1 << 20];
        for _ in 0..10 {
            assert!(fundo.read_at(0, &mut buf).unwrap() <= PARTE_MAXIMA_NA_REDE);
        }
    }

    #[test]
    fn le_tudo_em_partes() {
        let dados: Vec<u8> = (0..1_000_000u32).map(|i| i as u8).collect();
        let fundo = DeFundo::novo(Arc::new(MemSource(dados.clone())), Arc::default(), false);
        let mut buf = vec![0; dados.len()];
        assert_eq!(fundo.read_at(0, &mut buf).unwrap(), PARTE_MINIMA);
        let mut lidos = PARTE_MINIMA;
        while lidos < buf.len() {
            lidos += fundo.read_at(lidos as u64, &mut buf[lidos..]).unwrap();
        }
        assert!(buf == dados);
    }
}
