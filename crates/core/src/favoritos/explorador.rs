//! Lista uma pasta e junta os arquivos que são o mesmo log em dias diferentes.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::conferente::{Falha, LIMITE, Listar, listar_no_windows, servidor};
use super::modelo::{Dia, Formato, Modelo};
use crate::contagem::travar;
use crate::fio;

/// Uma pasta com mais nomes diferentes do que isto não é uma pasta de logs.
const MAIOR_LISTA: usize = 5_000;

/// Um log, com todos os seus dias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grupo {
    pub modelo: Modelo,
    pub arquivos: usize,
    pub recente: Option<Dia>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conteudo {
    /// Os que têm data primeiro, cada parte em ordem alfabética.
    pub grupos: Vec<Grupo>,
    /// Havia mais nomes do que os mostrados.
    pub cortado: bool,
}

pub enum Andamento {
    Listando,
    Pronta(Result<Conteudo, Falha>),
}

/// Uma pasta sendo lida em outra thread.
pub struct Exploracao {
    recebe: Receiver<Result<Conteudo, Falha>>,
    inicio: Instant,
}

impl Exploracao {
    /// Nunca espera. Depois de `Pronta`, não há mais nada a perguntar.
    pub fn andamento(&self, agora: Instant) -> Andamento {
        match self.recebe.try_recv() {
            Ok(r) => Andamento::Pronta(r),
            Err(TryRecvError::Empty) if agora < self.inicio + LIMITE => Andamento::Listando,
            Err(_) => Andamento::Pronta(Err(Falha::SemResposta)),
        }
    }

    pub fn limite(&self) -> Instant {
        self.inicio + LIMITE
    }
}

pub struct Explorador {
    /// Os servidores que ainda não responderam.
    ocupados: Arc<Mutex<HashSet<String>>>,
    listar: Arc<Listar>,
    avisar: Arc<dyn Fn() + Send + Sync>,
}

/// Libera o servidor e avisa a tela, mesmo se a leitura cair por um erro interno.
struct Fim {
    ocupados: Arc<Mutex<HashSet<String>>>,
    servidor: String,
    envia: Option<Sender<Result<Conteudo, Falha>>>,
    avisar: Arc<dyn Fn() + Send + Sync>,
}

impl Drop for Fim {
    fn drop(&mut self) {
        travar(&self.ocupados).remove(&self.servidor);
        self.envia = None;
        (self.avisar)();
    }
}

impl Explorador {
    pub fn novo(avisar: impl Fn() + Send + Sync + 'static) -> Self {
        Self::com(listar_no_windows, avisar)
    }

    /// Com outra forma de listar uma pasta, para testes.
    pub fn com(
        listar: impl Fn(&Path, &mut dyn FnMut(&str)) -> Result<(), Falha> + Send + Sync + 'static,
        avisar: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            ocupados: Arc::default(),
            listar: Arc::new(listar),
            avisar: Arc::new(avisar),
        }
    }

    /// Um servidor que ainda não respondeu à última pergunta não recebe outra.
    pub fn explorar(&self, pasta: &Path, agora: Instant) -> Exploracao {
        let (envia, recebe) = channel();
        let exploracao = Exploracao {
            recebe,
            inicio: agora,
        };
        let servidor = servidor(pasta);
        if !travar(&self.ocupados).insert(servidor.clone()) {
            let _ = envia.send(Err(Falha::SemResposta)); // quem recebe está logo acima
            return exploracao;
        }
        let fim = Fim {
            ocupados: self.ocupados.clone(),
            servidor,
            envia: Some(envia),
            avisar: self.avisar.clone(),
        };
        let (listar, pasta) = (self.listar.clone(), pasta.to_owned());
        fio::iniciar(move || {
            let fim = fim;
            let conteudo = juntar(&*listar, &pasta);
            if let Some(e) = &fim.envia {
                let _ = e.send(conteudo); // só falha se ninguém espera mais
            }
        });
        exploracao
    }
}

#[derive(Default)]
struct Juntos {
    texto: String,
    arquivos: usize,
    /// Quantos nomes cada formato explica, e o dia mais novo deles.
    formatos: Vec<(Formato, usize, Dia)>,
}

fn juntar(listar: &Listar, pasta: &Path) -> Result<Conteudo, Falha> {
    let mut juntos: HashMap<String, Juntos> = HashMap::new();
    let mut cortado = false;
    listar(pasta, &mut |nome| {
        let datas = Modelo::com_data(nome);
        let texto = datas.first().map_or(nome, |(m, _)| m.texto());
        let chave = texto.to_lowercase();
        if juntos.len() >= MAIOR_LISTA && !juntos.contains_key(&chave) {
            cortado = true;
            return;
        }
        let j = juntos.entry(chave).or_default();
        if j.arquivos == 0 {
            j.texto = texto.into();
        }
        j.arquivos += 1;
        for (m, dia) in &datas {
            // Um nome com duas datas tem só a primeira trocada.
            let Some(formato) = m.formato().filter(|_| m.texto() == texto) else {
                continue;
            };
            match j.formatos.iter_mut().find(|f| f.0 == formato) {
                Some(f) => (f.1, f.2) = (f.1 + 1, f.2.max(*dia)),
                None => j.formatos.push((formato, 1, *dia)),
            }
        }
    })?;
    let grupos = juntos.into_values().filter_map(|j| {
        // Entre dia/mês e mês/dia, o certo explica todos os nomes. No empate, o mais comum.
        let maior = j.formatos.iter().map(|f| f.1).max();
        let formato = j.formatos.iter().find(|f| Some(f.1) == maior);
        Some(Grupo {
            modelo: match formato {
                Some(f) => Modelo::novo(&j.texto, Some(f.0)).ok()?,
                None => Modelo::novo(&j.texto, None).ok()?,
            },
            arquivos: j.arquivos,
            recente: formato.map(|f| f.2),
        })
    });
    let mut grupos: Vec<_> = grupos.collect();
    grupos.sort_by_cached_key(|g| (g.recente.is_none(), g.modelo.texto().to_lowercase()));
    Ok(Conteudo { grupos, cortado })
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::time::Duration;

    fn com(nomes: &[&str]) -> Conteudo {
        let nomes: Vec<String> = nomes.iter().map(|n| (*n).into()).collect();
        let listar = move |_: &Path, cada: &mut dyn FnMut(&str)| {
            nomes.iter().for_each(|n| cada(n));
            Ok(())
        };
        juntar(&listar, Path::new("x")).unwrap()
    }

    fn resumo(c: &Conteudo) -> Vec<(String, usize, Option<String>)> {
        let g = c.grupos.iter();
        g.map(|g| {
            let dia = g.recente.map(|d| d.to_string());
            (g.modelo.texto().to_owned(), g.arquivos, dia)
        })
        .collect()
    }

    #[test]
    fn junta_os_dias_do_mesmo_log() {
        let c = com(&[
            "catalina.out",
            "app.2026-01-01.log",
            "App.2026-01-02.log",
            "app.agent.2026-01-02.log",
            "app.2025-12-31.log",
        ]);
        let dia = |d: &str| Some(d.to_owned());
        assert_eq!(
            resumo(&c),
            [
                ("app.agent.{data}.log".into(), 1, dia("02/01/2026")),
                ("app.{data}.log".into(), 3, dia("02/01/2026")),
                ("catalina.out".into(), 1, None),
            ]
        );
    }

    #[test]
    fn o_formato_e_o_que_explica_todos_os_nomes() {
        for nomes in [
            ["a.01-02-2026.log", "a.13-02-2026.log"],
            ["a.13-02-2026.log", "a.01-02-2026.log"],
        ] {
            let c = com(&nomes);
            assert_eq!(
                resumo(&c),
                [("a.{data}.log".into(), 2, Some("13/02/2026".into()))]
            );
        }
    }

    #[test]
    fn uma_pasta_enorme_e_cortada() {
        let nomes: Vec<String> = (0..MAIOR_LISTA + 3).map(|i| format!("x{i}y.txt")).collect();
        let nomes: Vec<&str> = nomes.iter().map(|n| &**n).collect();
        let c = com(&nomes);
        assert!(c.cortado);
        assert_eq!(c.grupos.len(), MAIOR_LISTA);
    }

    #[test]
    fn um_servidor_preso_nao_recebe_outra_pergunta() {
        let (soltar, preso) = channel::<()>();
        let preso = Mutex::new(preso);
        let e = Explorador::com(
            move |p, cada| {
                if p.starts_with(r"\\mau\x") {
                    let _ = travar(&preso).recv();
                }
                cada("a.log");
                Ok(())
            },
            || {},
        );
        let t = Instant::now();
        let ate = |x: &Exploracao, agora| {
            let inicio = Instant::now();
            loop {
                match x.andamento(agora) {
                    Andamento::Pronta(r) => return r,
                    Andamento::Listando => std::thread::sleep(Duration::from_millis(1)),
                }
                assert!(inicio.elapsed() < Duration::from_secs(20));
            }
        };
        let mau = e.explorar(Path::new(r"\\mau\x\logs"), t);
        assert!(matches!(mau.andamento(t), Andamento::Listando));
        assert_eq!(ate(&mau, t + LIMITE), Err(Falha::SemResposta));
        let outra = e.explorar(Path::new(r"\\mau\x\outra"), t);
        assert_eq!(ate(&outra, t), Err(Falha::SemResposta));
        let bom = e.explorar(Path::new(r"\\bom\x\logs"), t);
        assert_eq!(ate(&bom, t).unwrap().grupos.len(), 1);
        // Quando ele responde, volta a aceitar perguntas.
        drop(soltar);
        while !travar(&e.ocupados).is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let de_novo = e.explorar(Path::new(r"\\mau\x\logs"), t);
        assert_eq!(ate(&de_novo, t).unwrap().grupos.len(), 1);
    }
}
