//! Threads reaproveitadas.
//!
//! O driver de vídeo da NVIDIA reserva memória para cada thread criada no processo e não a devolve
//! quando ela termina. Criar uma a cada arquivo aberto, ou a cada conferência de um arquivo da
//! rede, faria a memória crescer sem parar.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::contagem::travar;

/// Quantas ficam paradas à espera de trabalho. Cada aba usa de duas a quatro, e uma thread parada
/// custa menos que criar outra depois.
const PARADAS: usize = 64;

type Trabalho = (Box<dyn FnOnce() + Send>, Sender<()>);

struct Fios(Mutex<Vec<Sender<Trabalho>>>);

static FIOS: Fios = Fios::novos();

/// Um trabalho em outra thread. Descartar não cancela nem espera.
pub struct Fio(Receiver<()>);

impl Fio {
    /// Volta quando o trabalho terminou e tudo o que era dele foi descartado.
    pub fn esperar(self) {
        let _ = self.0.recv(); // nada é enviado: o fim é o outro lado sumir
    }
}

/// Começa na hora, mesmo que outros trabalhos estejam em andamento.
pub fn iniciar(f: impl FnOnce() + Send + 'static) -> Fio {
    FIOS.iniciar(f)
}

impl Fios {
    const fn novos() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn iniciar(&'static self, f: impl FnOnce() + Send + 'static) -> Fio {
        let (terminou, espera) = channel();
        let trabalho: Trabalho = (Box::new(f), terminou);
        let parada = travar(&self.0).pop();
        let parada = parada.unwrap_or_else(|| {
            let (envia, recebe) = channel();
            let volta = envia.clone();
            std::thread::spawn(move || self.trabalhar(&recebe, &volta));
            envia
        });
        // Quem está em `FIOS` está esperando, e só sai depois de receber.
        let _ = parada.send(trabalho);
        Fio(espera)
    }

    fn trabalhar(&self, recebe: &Receiver<Trabalho>, volta: &Sender<Trabalho>) {
        while let Ok((f, terminou)) = recebe.recv() {
            // O erro já foi mostrado; quem espera só precisa saber que acabou.
            let _ = catch_unwind(AssertUnwindSafe(f));
            let mut paradas = travar(&self.0);
            if paradas.len() == PARADAS {
                return;
            }
            // Antes de avisar: quem esperou já pode reaproveitar esta.
            paradas.push(volta.clone());
            drop(paradas);
            drop(terminou);
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::thread::ThreadId;

    fn quem(fios: &'static Fios) -> ThreadId {
        let (envia, recebe) = channel();
        let fio = fios.iniciar(move || envia.send(std::thread::current().id()).unwrap());
        fio.esperar();
        recebe.recv().unwrap()
    }

    #[test]
    fn a_mesma_thread_serve_um_trabalho_depois_do_outro() {
        static F: Fios = Fios::novos();
        let primeira = quem(&F);
        assert!((0..100).all(|_| quem(&F) == primeira));
        // Nem um erro interno a perde.
        F.iniciar(|| panic!("de propósito")).esperar();
        assert_eq!(quem(&F), primeira);
    }

    #[test]
    fn trabalhos_ao_mesmo_tempo_nao_esperam_uns_pelos_outros() {
        static F: Fios = Fios::novos();
        let n = PARADAS + 4;
        for _ in 0..3 {
            // Só passa se todos estiverem em andamento juntos.
            let todos = Arc::new(Barrier::new(n + 1));
            let fios: Vec<Fio> = (0..n)
                .map(|_| {
                    let todos = todos.clone();
                    F.iniciar(move || {
                        todos.wait();
                    })
                })
                .collect();
            todos.wait();
            fios.into_iter().for_each(Fio::esperar);
            assert!(travar(&F.0).len() <= PARADAS);
        }
    }

    #[test]
    fn esperar_garante_que_tudo_foi_descartado() {
        static F: Fios = Fios::novos();
        let dado = Arc::new(());
        for _ in 0..200 {
            let dele = dado.clone();
            F.iniciar(move || drop(dele.clone())).esperar();
            assert_eq!(Arc::strong_count(&dado), 1);
        }
    }
}
