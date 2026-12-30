//! A lista de favoritos e as preferências, lidas e gravadas fora da thread da janela. A pasta do
//! usuário pode estar em um servidor.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustnotes_core::favoritos::guarda::{Guarda, Lida};
use rustnotes_core::favoritos::lista::Mudanca;
use rustnotes_core::fio;
use rustnotes_core::preferencias::Preferencias;

/// Com a barra aberta, de quanto em quanto tempo ver se outra janela mudou a lista.
const VIGIA: Duration = Duration::from_secs(3);
/// Quanto a janela espera pelas preferências antes de aparecer sem elas.
const ESPERA_DO_TEMA: Duration = Duration::from_millis(300);
/// Quanto o programa espera por uma gravação ao fechar.
const ESPERA_DO_FIM: Duration = Duration::from_secs(5);

enum Trabalho {
    Mudar(Mudanca),
    Preferir(Preferencias),
    Vigiar(bool),
}

#[derive(Default)]
struct Situacao {
    lida: Lida,
    erro: Option<String>,
    /// Mudanças pedidas que ainda não chegaram ao disco.
    pendentes: usize,
    versao: u64,
}

pub struct Disco {
    envia: Option<Sender<Trabalho>>,
    situacao: Arc<Mutex<Situacao>>,
    preferencias: Receiver<Preferencias>,
    fim: Receiver<()>,
}

/// O que mudou no disco desde a última vez.
pub struct Novidade {
    pub lida: Lida,
    pub erro: Option<String>,
}

fn travar(m: &Mutex<Situacao>) -> std::sync::MutexGuard<'_, Situacao> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Disco {
    pub fn novo(pasta: Option<PathBuf>, avisar: impl Fn() + Send + 'static) -> Self {
        let (envia, recebe) = channel();
        let (pronta, preferencias) = channel();
        let (acabou, fim) = channel();
        let situacao: Arc<Mutex<Situacao>> = Arc::default();
        let dela = situacao.clone();
        fio::iniciar(move || {
            match pasta {
                Some(p) => trabalhar(p, &recebe, &pronta, &dela, &avisar),
                None => sem_pasta(&recebe, &dela, &avisar),
            }
            drop(acabou);
        });
        Self {
            envia: Some(envia),
            situacao,
            preferencias,
            fim,
        }
    }

    /// As guardadas da última vez. Espera pouco: se demorarem, chegam por `atrasadas`.
    pub fn preferencias(&self) -> Option<Preferencias> {
        self.preferencias.recv_timeout(ESPERA_DO_TEMA).ok()
    }

    pub fn atrasadas(&self) -> Option<Preferencias> {
        self.preferencias.try_recv().ok()
    }

    fn enviar(&self, t: Trabalho) {
        if let Some(e) = &self.envia {
            let _ = e.send(t); // só falha se a thread caiu, e o erro já apareceu
        }
    }

    pub fn mudar(&self, m: Mudanca) {
        travar(&self.situacao).pendentes += 1;
        self.enviar(Trabalho::Mudar(m));
    }

    pub fn preferir(&self, p: Preferencias) {
        self.enviar(Trabalho::Preferir(p));
    }

    pub fn vigiar(&self, sim: bool) {
        self.enviar(Trabalho::Vigiar(sim));
    }

    /// `versao` guarda o que já foi visto. Com mudanças a caminho, a tela está na frente do disco.
    pub fn novidade(&self, versao: &mut u64) -> Option<Novidade> {
        let s = travar(&self.situacao);
        if s.versao == *versao || s.pendentes > 0 {
            return None;
        }
        *versao = s.versao;
        Some(Novidade {
            lida: s.lida.clone(),
            erro: s.erro.clone(),
        })
    }
}

impl Drop for Disco {
    fn drop(&mut self) {
        self.envia = None;
        let _ = self.fim.recv_timeout(ESPERA_DO_FIM);
    }
}

fn sem_pasta(recebe: &Receiver<Trabalho>, situacao: &Mutex<Situacao>, avisar: &dyn Fn()) {
    let erro = "O Windows não informou a pasta do usuário. Os favoritos não serão guardados.";
    travar(situacao).erro = Some(erro.into());
    loop {
        travar(situacao).versao += 1;
        avisar();
        match recebe.recv() {
            Ok(Trabalho::Mudar(m)) => {
                let mut s = travar(situacao);
                s.lida.lista.aplicar(&m);
                s.pendentes = s.pendentes.saturating_sub(1);
            }
            Ok(_) => {}
            Err(_) => return,
        }
    }
}

fn trabalhar(
    pasta: PathBuf,
    recebe: &Receiver<Trabalho>,
    pronta: &Sender<Preferencias>,
    situacao: &Mutex<Situacao>,
    avisar: &dyn Fn(),
) {
    let _ = pronta.send(Preferencias::ler(&pasta));
    avisar();
    let guarda = Guarda::nova(pasta.clone());
    let mut marca = guarda.marca().ok();
    let publicar = |lida: Result<Lida, String>, feitas: usize| {
        let mut s = travar(situacao);
        match lida {
            Ok(l) => (s.lida, s.erro) = (l, None),
            Err(e) => s.erro = Some(e),
        }
        s.pendentes = s.pendentes.saturating_sub(feitas);
        s.versao += 1;
        drop(s);
        avisar();
    };
    let ler = |g: &Guarda| {
        let lida = g.ler();
        lida.map_err(|e| format!("Não foi possível ler os favoritos: {e}"))
    };
    publicar(ler(&guarda), 0);
    let mut vigiando = false;
    loop {
        let t = if vigiando {
            recebe.recv_timeout(VIGIA)
        } else {
            recebe.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match t {
            Ok(Trabalho::Mudar(m)) => {
                let lida = guarda.mudar(&[m]);
                // Se não gravou, a tela volta ao que está no disco.
                if lida.is_err()
                    && let Ok(l) = guarda.ler()
                {
                    travar(situacao).lida = l;
                }
                let lida = lida.map_err(|e| format!("Não foi possível guardar os favoritos: {e}"));
                publicar(lida, 1);
                marca = guarda.marca().ok();
            }
            Ok(Trabalho::Preferir(p)) => {
                let _ = p.gravar(&pasta); // na próxima vez, só volta ao padrão
            }
            Ok(Trabalho::Vigiar(sim)) => vigiando = sim,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if vigiando {
            let agora = guarda.marca().ok();
            if agora != marca {
                marca = agora;
                publicar(ler(&guarda), 0);
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use rustnotes_core::favoritos::lista::Categoria;
    use std::time::Instant;

    fn esperar(d: &Disco, versao: &mut u64) -> Novidade {
        let t = Instant::now();
        loop {
            if let Some(n) = d.novidade(versao) {
                return n;
            }
            assert!(t.elapsed() < Duration::from_secs(20), "sem novidade");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn criar(nome: &str) -> Mudanca {
        Mudanca::Criar(Categoria::nova(nome, None))
    }

    #[test]
    fn fechar_logo_depois_de_mudar_nao_perde_nada() {
        let pasta = tempfile::tempdir().unwrap();
        for i in 0..5 {
            let d = Disco::novo(Some(pasta.path().into()), || {});
            d.mudar(criar(&i.to_string()));
        }
        let lida = Guarda::nova(pasta.path().into()).ler().unwrap();
        assert_eq!(lida.lista.categorias.len(), 5);
    }

    #[test]
    fn a_outra_janela_percebe_a_mudanca() {
        let pasta = tempfile::tempdir().unwrap();
        let [a, b] = [(); 2].map(|()| Disco::novo(Some(pasta.path().into()), || {}));
        let mut versao = 0;
        assert!(esperar(&b, &mut versao).lida.lista.categorias.is_empty());
        b.vigiar(true);
        a.mudar(criar("Produção"));
        let n = esperar(&b, &mut versao);
        assert_eq!(n.lida.lista.categorias[0].nome, "Produção");
    }

    #[test]
    fn se_nao_gravar_a_tela_volta_ao_disco_e_diz_por_que() {
        let pasta = tempfile::tempdir().unwrap();
        // Um arquivo no lugar da pasta.
        let ruim = pasta.path().join("x");
        std::fs::write(&ruim, "").unwrap();
        let d = Disco::novo(Some(ruim), || {});
        let mut versao = 0;
        esperar(&d, &mut versao);
        d.mudar(criar("Produção"));
        let n = esperar(&d, &mut versao);
        assert!(n.erro.unwrap().contains("guardar"));
        assert!(n.lida.lista.categorias.is_empty());
    }
}
