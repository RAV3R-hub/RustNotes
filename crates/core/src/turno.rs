//! De quem é a vez entre documentos abertos ao mesmo tempo.
//!
//! O documento visível nunca espera aqui. Os ocultos esperam a tela dele, e poucos varrem ao
//! mesmo tempo: em um HD ou por uma VPN, muitas leituras longas juntas seriam mais lentas.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::contagem::travar;

const OCULTOS_NO_DISCO: usize = 2;
const OCULTOS_NA_REDE: usize = 1;
/// Com outros na fila, quanto tempo um documento fica com a vez.
const TEMPO_DA_POSSE: Duration = Duration::from_secs(3);
/// Quem passa este tempo sem ler perde a vez.
const POSSE_OCIOSA: Duration = Duration::from_millis(500);
/// Pela rede, o documento visível ainda está varrendo se leu há menos que isto.
const FOLGA_DO_VISIVEL: Duration = Duration::from_secs(1);
/// Depois disto, um oculto lê uma parte mesmo que a tela não pare de ler.
const ESPERA_PELA_TELA: Duration = Duration::from_secs(2);
/// De quanto em quanto tempo quem espera confere se ainda precisa esperar.
const CONFERENCIA: Duration = Duration::from_millis(50);

struct Posse {
    quem: u64,
    lendo: usize,
    desde: Instant,
    ultimo_uso: Instant,
}

/// O disco ou a rede.
struct Recurso {
    ocultos: usize,
    telas_lendo: usize,
    tela_livre_em: Option<Instant>,
    /// De quem é a pausa e até quando.
    pausa: Option<(u64, Instant)>,
    visivel_varrendo: usize,
    visivel_varreu_ate: Option<Instant>,
    posses: Vec<Posse>,
    fila: Vec<u64>,
}

impl Recurso {
    const fn novo(ocultos: usize) -> Self {
        Self {
            ocultos,
            telas_lendo: 0,
            tela_livre_em: None,
            pausa: None,
            visivel_varrendo: 0,
            visivel_varreu_ate: None,
            posses: Vec::new(),
            fila: Vec::new(),
        }
    }

    fn tela_ocupada(&self, agora: Instant) -> bool {
        self.telas_lendo > 0 || self.tela_livre_em.is_some_and(|t| t > agora)
    }

    fn cedendo_ao_visivel(&self, agora: Instant) -> bool {
        self.pausa.is_some_and(|(_, t)| t > agora)
            || self.visivel_varrendo > 0
            || self.visivel_varreu_ate.is_some_and(|t| t > agora)
    }

    /// Entra na fila ou, se chegou a hora, fica com a vez.
    fn tomar(&mut self, quem: u64, agora: Instant) -> bool {
        self.posses
            .retain(|p| p.lendo > 0 || agora - p.ultimo_uso < POSSE_OCIOSA);
        if let Some(i) = self.posses.iter().position(|p| p.quem == quem) {
            let p = &mut self.posses[i];
            let venceu = p.lendo == 0 && agora - p.desde > TEMPO_DA_POSSE;
            if !venceu || self.fila.is_empty() {
                p.lendo += 1;
                return true;
            }
            self.posses.swap_remove(i);
        }
        if !self.fila.contains(&quem) {
            self.fila.push(quem);
        }
        if self.posses.len() >= self.ocultos || self.fila[0] != quem {
            return false;
        }
        self.fila.remove(0);
        self.posses.push(Posse {
            quem,
            lendo: 1,
            desde: agora,
            ultimo_uso: agora,
        });
        true
    }
}

struct Estado {
    disco: Recurso,
    rede: Recurso,
}

impl Estado {
    fn recurso(&mut self, rede: bool) -> &mut Recurso {
        if rede {
            &mut self.rede
        } else {
            &mut self.disco
        }
    }
}

pub(crate) struct Turno {
    estado: Mutex<Estado>,
    mudou: Condvar,
}

/// Um só para o programa inteiro.
#[cfg(not(test))]
pub(crate) static TURNO: Turno = Turno::novo();

/// Quem varre e em que situação está, que pode mudar durante a espera.
pub(crate) struct Quem<'a> {
    pub id: u64,
    pub oculto: &'a dyn Fn() -> bool,
    pub desistiu: &'a dyn Fn() -> bool,
}

enum Papel {
    Livre,
    Visivel,
    Oculto(u64),
}

/// Uma leitura em andamento.
pub(crate) struct Leitura<'a> {
    turno: &'a Turno,
    rede: bool,
    papel: Papel,
}

impl Turno {
    pub const fn novo() -> Self {
        Self {
            estado: Mutex::new(Estado {
                disco: Recurso::novo(OCULTOS_NO_DISCO),
                rede: Recurso::novo(OCULTOS_NA_REDE),
            }),
            mudou: Condvar::new(),
        }
    }

    pub fn tela_comecou(&self, rede: bool) {
        travar(&self.estado).recurso(rede).telas_lendo += 1;
    }

    pub fn tela_terminou(&self, rede: bool, livre_em: Instant) {
        let mut e = travar(&self.estado);
        let r = e.recurso(rede);
        r.telas_lendo -= 1;
        r.tela_livre_em = Some(livre_em);
    }

    /// A pessoa está rolando o documento visível, que está na rede.
    pub fn pausar_na_rede(&self, quem: u64, ate: Instant) {
        travar(&self.estado).rede.pausa = Some((quem, ate));
    }

    pub fn acabar_a_pausa(&self, de_quem: u64) {
        let mut e = travar(&self.estado);
        if e.rede.pausa.take_if(|(q, _)| *q == de_quem).is_some() {
            self.mudou.notify_all();
        }
    }

    /// Alguém que esperava pode não precisar mais.
    pub fn avisar(&self) {
        self.mudou.notify_all();
    }

    /// Espera a vez de varrer.
    pub fn entrar(&self, quem: &Quem<'_>, rede: bool) -> Leitura<'_> {
        let papel = self.esperar(quem, rede);
        Leitura {
            turno: self,
            rede,
            papel,
        }
    }

    fn esperar(&self, quem: &Quem<'_>, rede: bool) -> Papel {
        let inicio = Instant::now();
        let mut e = travar(&self.estado);
        loop {
            let r = e.recurso(rede);
            let agora = Instant::now();
            let desistiu = (quem.desistiu)();
            if desistiu || !(quem.oculto)() {
                r.fila.retain(|q| *q != quem.id);
                if desistiu || !rede {
                    return Papel::Livre;
                }
                r.visivel_varrendo += 1;
                return Papel::Visivel;
            }
            let espera_a_tela = r.tela_ocupada(agora) && inicio.elapsed() < ESPERA_PELA_TELA;
            if !espera_a_tela && !r.cedendo_ao_visivel(agora) && r.tomar(quem.id, agora) {
                return Papel::Oculto(quem.id);
            }
            let r = self.mudou.wait_timeout(e, CONFERENCIA);
            e = r.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Drop for Leitura<'_> {
    fn drop(&mut self) {
        let agora = Instant::now();
        let mut e = travar(&self.turno.estado);
        let r = e.recurso(self.rede);
        match self.papel {
            Papel::Livre => return,
            Papel::Visivel => {
                r.visivel_varrendo -= 1;
                r.visivel_varreu_ate = Some(agora + FOLGA_DO_VISIVEL);
            }
            Papel::Oculto(id) => {
                if let Some(p) = r.posses.iter_mut().find(|p| p.quem == id) {
                    p.lendo -= 1;
                    p.ultimo_uso = agora;
                }
            }
        }
        self.turno.mudou.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::channel;

    const CEDO: Duration = Duration::from_millis(150);
    const TARDE: Duration = Duration::from_secs(10);

    fn oculto(id: u64) -> Quem<'static> {
        Quem {
            id,
            oculto: &|| true,
            desistiu: &|| false,
        }
    }

    fn visivel(id: u64) -> Quem<'static> {
        Quem {
            oculto: &|| false,
            ..oculto(id)
        }
    }

    /// Avisa quando `quem` consegue a vez.
    fn tentar(t: &Arc<Turno>, id: u64, rede: bool) -> std::sync::mpsc::Receiver<()> {
        let (t, (envia, recebe)) = (t.clone(), channel());
        std::thread::spawn(move || {
            let _l = t.entrar(&oculto(id), rede);
            let _ = envia.send(());
        });
        recebe
    }

    #[test]
    fn poucos_ocultos_varrem_ao_mesmo_tempo() {
        for (rede, limite) in [(false, OCULTOS_NO_DISCO), (true, OCULTOS_NA_REDE)] {
            let t = Arc::new(Turno::novo());
            let (lendo, maior) = (AtomicUsize::new(0), AtomicUsize::new(0));
            std::thread::scope(|s| {
                for id in 0..6 {
                    let (t, lendo, maior) = (&t, &lendo, &maior);
                    s.spawn(move || {
                        for _ in 0..20 {
                            let l = t.entrar(&oculto(id), rede);
                            maior.fetch_max(
                                lendo.fetch_add(1, Ordering::SeqCst) + 1,
                                Ordering::SeqCst,
                            );
                            std::thread::sleep(Duration::from_millis(1));
                            lendo.fetch_sub(1, Ordering::SeqCst);
                            drop(l);
                        }
                    });
                }
            });
            assert_eq!(maior.load(Ordering::SeqCst), limite);
        }
    }

    #[test]
    fn o_visivel_nao_espera_e_o_oculto_o_deixa_passar_na_rede() {
        let t = Arc::new(Turno::novo());
        let _ocultos = [1, 2].map(|id| t.entrar(&oculto(id), false));
        let _visivel = t.entrar(&visivel(3), false);
        let varrendo = t.entrar(&visivel(3), true);
        let oculto = tentar(&t, 4, true);
        assert!(oculto.recv_timeout(CEDO).is_err());
        drop(varrendo);
        assert!(oculto.recv_timeout(CEDO).is_err(), "ele ainda vai ler mais");
        assert!(oculto.recv_timeout(TARDE).is_ok());
    }

    #[test]
    fn os_ocultos_esperam_a_tela_e_a_rolagem() {
        let t = Arc::new(Turno::novo());
        t.tela_comecou(false);
        let oculto = tentar(&t, 1, false);
        assert!(oculto.recv_timeout(CEDO).is_err());
        // O disco ocupado não atrasa a rede.
        assert!(tentar(&t, 2, true).recv_timeout(TARDE).is_ok());
        t.tela_terminou(false, Instant::now());
        assert!(oculto.recv_timeout(TARDE).is_ok());
        t.pausar_na_rede(9, Instant::now() + 2 * CEDO);
        let oculto = tentar(&t, 1, true);
        assert!(oculto.recv_timeout(CEDO).is_err());
        assert!(oculto.recv_timeout(TARDE).is_ok());
        t.pausar_na_rede(9, Instant::now() + 100 * TARDE);
        let oculto = tentar(&t, 1, true);
        t.acabar_a_pausa(8);
        assert!(oculto.recv_timeout(CEDO).is_err(), "a pausa é de outro");
        t.acabar_a_pausa(9);
        assert!(oculto.recv_timeout(TARDE).is_ok());
    }

    #[test]
    fn mostrar_ou_fechar_acaba_com_a_espera() {
        for fechar in [false, true] {
            let t = Turno::novo();
            let _outro = t.entrar(&oculto(1), true);
            let mudou = AtomicBool::new(false);
            let ja = || mudou.load(Ordering::SeqCst);
            std::thread::scope(|s| {
                s.spawn(|| {
                    std::thread::sleep(CEDO);
                    mudou.store(true, Ordering::SeqCst);
                    t.avisar();
                });
                let quem = Quem {
                    id: 2,
                    oculto: &|| fechar || !ja(),
                    desistiu: &|| fechar && ja(),
                };
                let inicio = Instant::now();
                drop(t.entrar(&quem, true));
                assert!(inicio.elapsed() >= CEDO);
            });
            assert!(travar(&t.estado).rede.fila.is_empty());
        }
    }

    #[test]
    fn quem_demora_passa_a_vez() {
        let mut r = Recurso::novo(1);
        let t = Instant::now();
        let s = Duration::from_secs;
        let terminar = |r: &mut Recurso, em| {
            r.posses[0].lendo -= 1;
            r.posses[0].ultimo_uso = em;
        };
        assert!(r.tomar(1, t));
        terminar(&mut r, t + s(4));
        assert!(r.tomar(1, t + s(4)), "sem ninguém na fila, continua");
        assert!(!r.tomar(2, t + s(4)));
        terminar(&mut r, t + s(5));
        assert!(!r.tomar(1, t + s(5)), "outro está esperando");
        assert!(r.tomar(2, t + s(5)));
        terminar(&mut r, t + s(5));
        assert!(!r.tomar(1, t + s(5)));
        assert!(r.tomar(1, t + s(6)), "o outro parou de ler");
    }
}
