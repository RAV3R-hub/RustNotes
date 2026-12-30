//! Uma extração por vez: juntas, elas disputariam o disco, a memória e o espaço livre.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::contagem::travar;

/// De quanto em quanto tempo quem espera confere se ainda precisa esperar.
const CONFERENCIA: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Estado {
    ocupada: bool,
    proxima_senha: u64,
    /// Em ordem de chegada.
    esperando: Vec<u64>,
}

#[derive(Default)]
pub(crate) struct Fila {
    estado: Mutex<Estado>,
    mudou: Condvar,
}

impl Fila {
    pub fn ocupada(&self) -> bool {
        let e = travar(&self.estado);
        e.ocupada || !e.esperando.is_empty()
    }

    /// Espera a vez; `ao_esperar` só é chamada se for preciso. Falso se `parar` veio antes.
    pub fn entrar(&self, parar: impl Fn() -> bool, ao_esperar: impl FnOnce()) -> bool {
        let mut e = travar(&self.estado);
        let senha = e.proxima_senha;
        e.proxima_senha += 1;
        e.esperando.push(senha);
        if e.ocupada || e.esperando[0] != senha {
            ao_esperar();
        }
        while !parar() {
            if !e.ocupada && e.esperando[0] == senha {
                e.ocupada = true;
                e.esperando.remove(0);
                return true;
            }
            let r = self.mudou.wait_timeout(e, CONFERENCIA);
            e = r.unwrap_or_else(PoisonError::into_inner).0;
        }
        e.esperando.retain(|s| *s != senha);
        self.mudou.notify_all();
        false
    }

    pub fn sair(&self) {
        travar(&self.estado).ocupada = false;
        self.mudou.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn uma_por_vez_na_ordem_e_da_para_desistir() {
        let fila = Fila::default();
        assert!(fila.entrar(|| false, || panic!("não havia ninguém")));
        let desistir = AtomicBool::new(false);
        let ordem = Mutex::new(Vec::new());
        let esperar_fila = |n: usize| {
            while travar(&fila.estado).esperando.len() != n {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        std::thread::scope(|s| {
            let desistente = s.spawn(|| fila.entrar(|| desistir.load(Ordering::SeqCst), || {}));
            esperar_fila(1);
            for n in 0..3 {
                let (fila, ordem) = (&fila, &ordem);
                s.spawn(move || {
                    let mut esperou = false;
                    assert!(fila.entrar(|| false, || esperou = true));
                    assert!(esperou);
                    travar(ordem).push(n);
                    fila.sair();
                });
                esperar_fila(n + 2);
            }
            desistir.store(true, Ordering::SeqCst);
            assert!(!desistente.join().unwrap());
            assert!(travar(&ordem).is_empty());
            fila.sair();
        });
        assert_eq!(*travar(&ordem), [0, 1, 2]);
        assert!(!fila.ocupada());
    }
}
