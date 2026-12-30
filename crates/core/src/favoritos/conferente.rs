//! Descobre em segundo plano quais logs existem hoje.
//!
//! Quem pergunta nunca espera: recebe a última resposta. Uma consulta a um servidor desligado pode
//! demorar muito, e o Windows não garante que dê para cancelá-la. Por isso cada servidor tem no
//! máximo uma, e uma presa não ocupa a vez dos outros.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::modelo::{Combina, Dia, Modelo};
use crate::contagem::travar;
use crate::fio;

/// Depois disto, a tela diz que o servidor não respondeu.
pub const LIMITE: Duration = Duration::from_secs(10);
const COM_FALTA: Duration = Duration::from_secs(60);
const SEM_FALTA: Duration = Duration::from_secs(600);
const DEPOIS_DE_FALHAR: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(600),
];
/// Consultas ao mesmo tempo, sem contar as presas.
const JUNTAS: usize = 4;
/// Contando as presas.
const NO_MAXIMO: usize = 16;
/// Quantos dias de cada log ficam na memória.
const DIAS: usize = 32;

/// Um favorito, para quem confere.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Alvo {
    pub pasta: PathBuf,
    pub modelo: Modelo,
}

/// Por que não houve resposta. Nenhuma delas quer dizer que o log não existe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Falha {
    PastaNaoExiste,
    SemAcesso,
    SemResposta,
    /// A letra não está ligada a nenhum disco.
    SemUnidade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Situacao {
    /// Ainda não há resposta para hoje.
    Verificando,
    Encontrado,
    /// A pasta foi lida até o fim, e o log não está nela.
    NaoEncontrado,
    Falhou(Falha),
}

#[derive(Clone, Debug)]
pub struct Resposta {
    pub situacao: Situacao,
    /// Há uma consulta em andamento ou na fila.
    pub conferindo: bool,
    /// O nome como está no disco, se foi encontrado.
    pub nome: Option<String>,
    /// Quando a última consulta terminou.
    pub quando: Option<Instant>,
    /// Quando haverá outra.
    pub proxima: Option<Instant>,
}

/// Chama a função com cada arquivo da pasta. Só é um sucesso se chegar ao fim.
pub(super) type Listar = dyn Fn(&Path, &mut dyn FnMut(&str)) -> Result<(), Falha> + Send + Sync;

pub struct Conferente {
    estado: Arc<Mutex<Estado>>,
    listar: Arc<Listar>,
    avisar: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Estado {
    pastas: HashMap<String, Pasta>,
    andando: Vec<Consulta>,
    ultima: u64,
}

struct Consulta {
    numero: u64,
    pasta: String,
    servidor: String,
    inicio: Instant,
}

impl Consulta {
    fn presa(&self, agora: Instant) -> bool {
        agora.saturating_duration_since(self.inicio) >= LIMITE
    }
}

#[derive(Default)]
struct Pasta {
    servidor: String,
    /// A última lista completa.
    lista: Option<Lista>,
    /// Se a última consulta falhou.
    falha: Option<Falha>,
    falhas: usize,
    /// O dia e os modelos da última consulta.
    dia: Option<Dia>,
    perguntados: Vec<Modelo>,
    quando: Option<Instant>,
    proxima: Option<Instant>,
    /// Alguém pediu para conferir já.
    ja: bool,
}

struct Lista {
    dia: Dia,
    achados: HashMap<Modelo, Achados>,
}

#[derive(Default)]
struct Achados {
    hoje: Option<String>,
    outros: BTreeMap<Dia, String>,
}

fn chave(pasta: &Path) -> String {
    let texto = pasta.to_string_lossy().to_lowercase().replace('/', "\\");
    texto.trim_end_matches('\\').to_owned()
}

/// Quem responde pela pasta: o servidor ou a letra do disco.
pub(super) fn servidor(pasta: &Path) -> String {
    let Some(Component::Prefix(p)) = pasta.components().next() else {
        return String::new();
    };
    match p.kind() {
        Prefix::UNC(s, _) | Prefix::VerbatimUNC(s, _) => s.to_string_lossy().to_lowercase(),
        Prefix::Disk(l) | Prefix::VerbatimDisk(l) => char::from(l).to_lowercase().collect(),
        _ => String::new(),
    }
}

fn procurar(
    listar: &Listar,
    pasta: &Path,
    modelos: &[Modelo],
    hoje: Dia,
) -> Result<HashMap<Modelo, Achados>, Falha> {
    let preparados: Vec<_> = modelos.iter().map(Modelo::preparar).collect();
    let mut achados: Vec<Achados> = modelos.iter().map(|_| Achados::default()).collect();
    listar(pasta, &mut |nome| {
        let minusculas = nome.to_lowercase();
        for (p, a) in preparados.iter().zip(&mut achados) {
            match p.combina(&minusculas) {
                Some(Combina::Fixo) => a.hoje = Some(nome.into()),
                Some(Combina::Do(d)) if d == hoje => a.hoje = Some(nome.into()),
                Some(Combina::Do(d)) => {
                    a.outros.insert(d, nome.into());
                    if a.outros.len() > DIAS {
                        a.outros.pop_first();
                    }
                }
                None => {}
            }
        }
    })?;
    Ok(modelos.iter().cloned().zip(achados).collect())
}

pub(super) fn listar_no_windows(pasta: &Path, cada: &mut dyn FnMut(&str)) -> Result<(), Falha> {
    let mut ler = || -> io::Result<()> {
        for item in std::fs::read_dir(pasta)? {
            let item = item?;
            if !item.file_type().is_ok_and(|t| t.is_dir()) {
                cada(&item.file_name().to_string_lossy());
            }
        }
        Ok(())
    };
    ler().map_err(|e| {
        let falha = motivo(&e);
        // O Windows dá o mesmo erro para uma letra desligada e para uma pasta que não existe.
        let raiz: PathBuf = pasta.components().take(2).collect();
        let com_letra = matches!(pasta.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
        if falha == Falha::PastaNaoExiste && com_letra && std::fs::metadata(raiz).is_err() {
            return Falha::SemUnidade;
        }
        falha
    })
}

fn motivo(e: &io::Error) -> Falha {
    match e.raw_os_error() {
        // Arquivo ou caminho não encontrado, e "não é uma pasta".
        Some(2 | 3 | 267) => Falha::PastaNaoExiste,
        // Acesso negado, senha recusada ou vencida, conta bloqueada, outra conta em uso.
        Some(5 | 65 | 86 | 1219 | 1326..=1331 | 1907 | 1909) => Falha::SemAcesso,
        _ => Falha::SemResposta,
    }
}

/// Se a consulta cair por um erro interno, a pasta não fica presa para sempre.
struct Fim {
    estado: Arc<Mutex<Estado>>,
    avisar: Arc<dyn Fn() + Send + Sync>,
    numero: u64,
    dia: Dia,
    resultado: Result<HashMap<Modelo, Achados>, Falha>,
}

impl Drop for Fim {
    fn drop(&mut self) {
        let resultado = std::mem::replace(&mut self.resultado, Err(Falha::SemResposta));
        travar(&self.estado).terminar(self.numero, self.dia, resultado, Instant::now());
        (self.avisar)();
    }
}

impl Estado {
    fn terminar(
        &mut self,
        numero: u64,
        dia: Dia,
        resultado: Result<HashMap<Modelo, Achados>, Falha>,
        agora: Instant,
    ) {
        let Some(i) = self.andando.iter().position(|c| c.numero == numero) else {
            return;
        };
        let consulta = self.andando.remove(i);
        let Some(p) = self.pastas.get_mut(&consulta.pasta) else {
            return;
        };
        p.quando = Some(agora);
        let espera = match resultado {
            Ok(achados) => {
                let falta = achados.values().any(|a| a.hoje.is_none());
                p.lista = Some(Lista { dia, achados });
                p.falha = None;
                p.falhas = 0;
                if falta { COM_FALTA } else { SEM_FALTA }
            }
            Err(f) => {
                p.falha = Some(f);
                p.falhas += 1;
                DEPOIS_DE_FALHAR[(p.falhas - 1).min(DEPOIS_DE_FALHAR.len() - 1)]
            }
        };
        p.proxima = Some(agora + espera);
    }

    fn servidor_preso(&self, servidor: &str, agora: Instant) -> bool {
        let dele = |c: &&Consulta| c.servidor == servidor;
        self.andando.iter().filter(dele).any(|c| c.presa(agora))
    }
}

impl Pasta {
    /// Já passou da hora de perguntar por estes modelos?
    fn deve(&self, modelos: &[Modelo], hoje: Dia, agora: Instant) -> bool {
        self.ja
            || self.dia != Some(hoje)
            || self.proxima.is_none_or(|p| p <= agora)
            || modelos.iter().any(|m| !self.perguntados.contains(m))
    }
}

impl Conferente {
    pub fn novo(avisar: impl Fn() + Send + Sync + 'static) -> Self {
        Self::com(listar_no_windows, avisar)
    }

    /// Com outra forma de listar uma pasta, para testes.
    pub fn com(
        listar: impl Fn(&Path, &mut dyn FnMut(&str)) -> Result<(), Falha> + Send + Sync + 'static,
        avisar: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            estado: Arc::default(),
            listar: Arc::new(listar),
            avisar: Arc::new(avisar),
        }
    }

    /// Confere a pasta na próxima chamada de `conferir`, sem esperar a hora dela.
    pub fn ja(&self, pasta: &Path) {
        let mut e = travar(&self.estado);
        if let Some(p) = e.pastas.get_mut(&chave(pasta)) {
            p.ja = true;
        }
    }

    /// Começa as consultas que já venceram, só destes alvos. Devolve quando chamar de novo.
    pub fn conferir(&self, alvos: &[Alvo], hoje: Dia, agora: Instant) -> Option<Instant> {
        let mut e = travar(&self.estado);
        let mut pedidos: Vec<(String, &Path, Vec<Modelo>)> = Vec::new();
        for a in alvos {
            let chave = chave(&a.pasta);
            let i = pedidos.iter().position(|p| p.0 == chave);
            let i = i.unwrap_or_else(|| {
                pedidos.push((chave, &a.pasta, Vec::new()));
                pedidos.len() - 1
            });
            if !pedidos[i].2.contains(&a.modelo) {
                pedidos[i].2.push(a.modelo.clone());
            }
        }
        let mut voltar: Option<Instant> = None;
        let mut em = |quando: Instant| {
            voltar = Some(voltar.map_or(quando, |v| v.min(quando)));
        };
        for (chave, pasta, modelos) in pedidos {
            let servidor = servidor(pasta);
            let p = e.pastas.entry(chave.clone()).or_default();
            p.servidor.clone_from(&servidor);
            if !p.deve(&modelos, hoje, agora) {
                p.proxima.into_iter().for_each(&mut em);
                continue;
            }
            // Uma presa volta a contar quando responder; aí a tela é avisada.
            let livres = e.andando.iter().filter(|c| !c.presa(agora)).count() < JUNTAS;
            let ocupado = e.andando.iter().any(|c| c.servidor == servidor);
            if ocupado || !livres || e.andando.len() >= NO_MAXIMO {
                continue;
            }
            e.ultima += 1;
            let numero = e.ultima;
            e.andando.push(Consulta {
                numero,
                pasta: chave.clone(),
                servidor,
                inicio: agora,
            });
            if let Some(p) = e.pastas.get_mut(&chave) {
                p.ja = false;
                p.dia = Some(hoje);
                p.perguntados.clone_from(&modelos);
                p.proxima = None;
            }
            let fim = Fim {
                estado: self.estado.clone(),
                avisar: self.avisar.clone(),
                numero,
                dia: hoje,
                resultado: Err(Falha::SemResposta),
            };
            let (listar, pasta) = (self.listar.clone(), pasta.to_owned());
            fio::iniciar(move || {
                // Inteiro: senão, só o campo viria para esta thread.
                let mut fim = fim;
                fim.resultado = procurar(&*listar, &pasta, &modelos, hoje);
            });
        }
        // Para a tela mudar quando uma consulta passar do limite.
        let limites = e.andando.iter().map(|c| c.inicio + LIMITE);
        limites.filter(|l| *l > agora).for_each(&mut em);
        voltar
    }

    pub fn resposta(&self, alvo: &Alvo, hoje: Dia, agora: Instant) -> Resposta {
        let e = travar(&self.estado);
        let chave = chave(&alvo.pasta);
        let nada = Pasta::default();
        let p = e.pastas.get(&chave).unwrap_or(&nada);
        let modelos = std::slice::from_ref(&alvo.modelo);
        let andando = e.andando.iter().any(|c| c.pasta == chave);
        let achados = p
            .lista
            .as_ref()
            .and_then(|l| Some((l.dia, l.achados.get(&alvo.modelo)?)));
        let de_hoje = achados.filter(|(dia, _)| *dia == hoje).map(|a| a.1);
        let preso = e.servidor_preso(&servidor(&alvo.pasta), agora);
        let situacao = match (preso, p.falha, de_hoje) {
            (true, ..) => Situacao::Falhou(Falha::SemResposta),
            (_, Some(f), _) if p.dia == Some(hoje) => Situacao::Falhou(f),
            (_, _, Some(a)) if a.hoje.is_some() => Situacao::Encontrado,
            (_, _, Some(_)) => Situacao::NaoEncontrado,
            _ => Situacao::Verificando,
        };
        Resposta {
            situacao,
            conferindo: !preso && (andando || p.deve(modelos, hoje, agora)),
            nome: de_hoje.and_then(|a| a.hoje.clone()),
            quando: p.quando,
            proxima: p.proxima,
        }
    }

    /// Os outros dias que existem, do mais novo ao mais antigo.
    pub fn outros(&self, alvo: &Alvo, hoje: Dia) -> Vec<(Dia, String)> {
        let e = travar(&self.estado);
        let lista = e
            .pastas
            .get(&chave(&alvo.pasta))
            .and_then(|p| p.lista.as_ref());
        let Some((dia, a)) = lista.and_then(|l| Some((l.dia, l.achados.get(&alvo.modelo)?))) else {
            return Vec::new();
        };
        // De uma lista de ontem, o "hoje" dela é agora um dos outros.
        let mut outros = a.outros.clone();
        if let (Some(n), true, Some(_)) = (&a.hoje, dia != hoje, alvo.modelo.formato()) {
            outros.insert(dia, n.clone());
        }
        outros.remove(&hoje);
        outros.into_iter().rev().collect()
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::mpsc::{Sender, channel};

    fn dia() -> Dia {
        Dia::novo(2026, 1, 2).unwrap()
    }

    fn alvo(pasta: &str, modelo: &str) -> Alvo {
        Alvo {
            pasta: pasta.into(),
            modelo: Modelo::novo(modelo, None).unwrap(),
        }
    }

    type Pastas = Arc<Mutex<HashMap<String, Result<Vec<&'static str>, Falha>>>>;

    /// Pastas de mentira. Uma que não está no mapa segura a consulta até o fim do teste.
    struct Cena {
        c: Conferente,
        pastas: Pastas,
        consultas: Arc<Mutex<Vec<String>>>,
        juntas: Arc<AtomicUsize>,
        _soltar: Sender<()>,
    }

    impl Cena {
        fn nova(pastas: &[(&str, Result<Vec<&'static str>, Falha>)]) -> Self {
            let mapa = pastas.iter().map(|(p, r)| ((*p).to_owned(), r.clone()));
            let pastas: Pastas = Arc::new(Mutex::new(mapa.collect()));
            let consultas: Arc<Mutex<Vec<String>>> = Arc::default();
            let juntas = Arc::new(AtomicUsize::new(0));
            let (soltar, preso) = channel::<()>();
            let preso = Arc::new(Mutex::new(preso));
            let (dela, feitas, n) = (pastas.clone(), consultas.clone(), juntas.clone());
            let listar = move |pasta: &Path, cada: &mut dyn FnMut(&str)| {
                let nome = pasta.to_string_lossy().into_owned();
                n.fetch_add(1, SeqCst);
                travar(&feitas).push(nome.clone());
                let r = travar(&dela).get(&nome).cloned();
                let r = r.unwrap_or_else(|| {
                    let _ = travar(&preso).recv();
                    Err(Falha::SemResposta)
                });
                n.fetch_sub(1, SeqCst);
                r?.into_iter().for_each(cada);
                Ok(())
            };
            Self {
                c: Conferente::com(listar, || {}),
                pastas,
                consultas,
                juntas,
                _soltar: soltar,
            }
        }

        fn mudar(&self, pasta: &str, r: Result<Vec<&'static str>, Falha>) {
            travar(&self.pastas).insert(pasta.into(), r);
        }

        fn feitas(&self) -> usize {
            travar(&self.consultas).len()
        }

        fn esperar(&self, cond: impl Fn(&Self) -> bool) {
            let t = Instant::now();
            while !cond(self) {
                assert!(t.elapsed() < Duration::from_secs(20), "não aconteceu");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        fn andando(&self) -> usize {
            travar(&self.c.estado).andando.len()
        }

        /// Confere e espera todas responderem.
        fn conferir(&self, alvos: &[Alvo], hoje: Dia, agora: Instant) {
            self.c.conferir(alvos, hoje, agora);
            self.esperar(|s| s.andando() == 0);
        }

        fn situacao(&self, a: &Alvo, agora: Instant) -> Situacao {
            self.c.resposta(a, dia(), agora).situacao
        }
    }

    const P: &str = r"\\um\logs";

    #[test]
    fn uma_consulta_responde_por_todos_os_logs_da_pasta() {
        let nomes = vec![
            "App.2026-01-02.log",
            "app.2026-01-01.log",
            "app.2025-12-30.log",
            "app.agent.2026-01-01.log",
            "catalina.out",
        ];
        let c = Cena::nova(&[(P, Ok(nomes))]);
        let app = alvo(P, "app.{data}.log");
        let agente = alvo(r"\\UM\logs\", "app.agent.{data}.log");
        let fixo = alvo(P, "catalina.out");
        let falta = alvo(P, "outro.out");
        let todos = [app.clone(), agente.clone(), fixo.clone(), falta.clone()];
        let t = Instant::now();
        assert_eq!(c.situacao(&app, t), Situacao::Verificando);
        c.conferir(&todos, dia(), t);
        assert_eq!(c.feitas(), 1);
        let r = c.c.resposta(&app, dia(), t);
        assert_eq!(r.situacao, Situacao::Encontrado);
        assert_eq!(r.nome.as_deref(), Some("App.2026-01-02.log"));
        let outros = c.c.outros(&app, dia());
        let outros: Vec<_> = outros.iter().map(|o| &*o.1).collect();
        assert_eq!(outros, ["app.2026-01-01.log", "app.2025-12-30.log"]);
        // O de hoje do outro log não serve para o agente.
        let r = c.c.resposta(&agente, dia(), t);
        assert_eq!(r.situacao, Situacao::NaoEncontrado);
        assert_eq!(c.c.outros(&agente, dia())[0].0.to_string(), "01/01/2026");
        assert_eq!(c.situacao(&fixo, t), Situacao::Encontrado);
        assert_eq!(c.situacao(&falta, t), Situacao::NaoEncontrado);
    }

    #[test]
    fn sem_resposta_nunca_vira_nao_encontrado() {
        let a = alvo(P, "app.{data}.log");
        for f in [
            Falha::SemResposta,
            Falha::SemAcesso,
            Falha::PastaNaoExiste,
            Falha::SemUnidade,
        ] {
            let c = Cena::nova(&[(P, Err(f))]);
            let t = Instant::now();
            c.conferir(std::slice::from_ref(&a), dia(), t);
            assert_eq!(c.situacao(&a, t), Situacao::Falhou(f));
            // Nem depois de já ter dito que faltava.
            c.mudar(P, Ok(vec![]));
            c.c.ja(&a.pasta);
            c.conferir(std::slice::from_ref(&a), dia(), t);
            assert_eq!(c.situacao(&a, t), Situacao::NaoEncontrado);
            c.mudar(P, Err(f));
            c.c.ja(&a.pasta);
            c.conferir(std::slice::from_ref(&a), dia(), t);
            assert_eq!(c.situacao(&a, t), Situacao::Falhou(f));
        }
    }

    #[test]
    fn um_servidor_preso_nao_atrasa_os_outros() {
        let bons: Vec<String> = (0..6).map(|i| format!(r"\\bom{i}\logs")).collect();
        let mapa: Vec<_> = bons.iter().map(|b| (&**b, Ok(vec!["a.log"]))).collect();
        let c = Cena::nova(&mapa);
        let presos: Vec<_> = (0..4)
            .map(|i| alvo(&format!(r"\\mau{i}\x"), "a.log"))
            .collect();
        let vizinho = alvo(r"\\mau0\y", "a.log");
        let mut alvos = presos.clone();
        alvos.push(vizinho.clone());
        alvos.extend(bons.iter().map(|b| alvo(b, "a.log")));
        let t = Instant::now();
        let volta = c.c.conferir(&alvos, dia(), t);
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "quem pergunta não espera"
        );
        c.esperar(|c| c.feitas() == 4);
        // As quatro vagas estão com os presos, até o limite.
        assert_eq!(volta, Some(t + LIMITE));
        assert_eq!(c.situacao(&presos[0], t), Situacao::Verificando);
        let depois = t + LIMITE;
        for a in presos.iter().chain([&vizinho]) {
            let esperado = Situacao::Falhou(Falha::SemResposta);
            assert_eq!(c.situacao(a, depois), esperado);
        }
        for _ in 0..3 {
            c.c.conferir(&alvos, dia(), depois);
            c.esperar(|c| c.andando() == 4);
        }
        for b in &alvos[5..] {
            assert_eq!(c.situacao(b, depois), Situacao::Encontrado);
        }
        // Nenhuma outra consulta ao servidor preso, nem de outra pasta dele, por mais que passe.
        c.c.ja(&presos[0].pasta);
        c.c.conferir(&alvos[..5], dia(), depois + Duration::from_secs(9999));
        assert_eq!(c.feitas(), 4 + 6);
    }

    #[test]
    fn no_maximo_quatro_de_cada_vez() {
        let c = Cena::nova(&[]);
        let alvos: Vec<_> = (0..40)
            .map(|i| alvo(&format!(r"\\s{i}\x"), "a.log"))
            .collect();
        let t = Instant::now();
        c.c.conferir(&alvos, dia(), t);
        c.c.conferir(&alvos, dia(), t);
        c.esperar(|c| c.juntas.load(SeqCst) == 4);
        assert_eq!(c.andando(), 4);
        // E, com todas presas, há um teto.
        for i in 1..20 {
            c.c.conferir(&alvos, dia(), t + LIMITE * i);
        }
        assert_eq!(c.andando(), NO_MAXIMO);
    }

    #[test]
    fn a_resposta_atrasada_ainda_vale() {
        let c = Cena::nova(&[]);
        let a = alvo(P, "a.log");
        let t = Instant::now();
        c.c.conferir(std::slice::from_ref(&a), dia(), t);
        let achados = HashMap::from([(
            a.modelo.clone(),
            Achados {
                hoje: Some("a.log".into()),
                ..Achados::default()
            },
        )]);
        let depois = t + LIMITE * 3;
        assert_eq!(c.situacao(&a, depois), Situacao::Falhou(Falha::SemResposta));
        travar(&c.c.estado).terminar(1, dia(), Ok(achados), depois);
        assert_eq!(c.situacao(&a, depois), Situacao::Encontrado);
    }

    #[test]
    fn a_espera_cresce_depois_de_falhar() {
        let c = Cena::nova(&[(P, Err(Falha::SemResposta))]);
        let a = [alvo(P, "a.log")];
        let mut agora = Instant::now();
        for espera in [60, 120, 300, 600, 600] {
            c.conferir(&a, dia(), agora);
            let feitas = c.feitas();
            let volta = c.c.conferir(&a, dia(), agora).unwrap();
            assert_eq!(c.feitas(), feitas, "ainda não é hora");
            let falta = volta.duration_since(agora);
            assert!(falta.as_secs().abs_diff(espera) <= 1, "{falta:?} {espera}");
            // A hora da falha é a do relógio de verdade; o teste anda na frente dele.
            travar(&c.c.estado).pastas.get_mut(P).unwrap().proxima = Some(agora);
            agora += Duration::from_millis(1);
        }
        c.mudar(P, Ok(vec!["a.log"]));
        c.c.ja(Path::new(P));
        c.conferir(&a, dia(), agora);
        let falta =
            c.c.conferir(&a, dia(), agora)
                .unwrap()
                .duration_since(agora);
        assert!(falta.as_secs().abs_diff(600) <= 1);
        // Um modelo novo na mesma pasta não espera a hora dela.
        let novo = [a[0].clone(), alvo(P, "b.log")];
        c.conferir(&novo, dia(), agora);
        assert_eq!(c.situacao(&novo[1], agora), Situacao::NaoEncontrado);
    }

    #[test]
    fn no_dia_seguinte_tudo_e_conferido_de_novo() {
        let c = Cena::nova(&[(P, Ok(vec!["app.2026-01-02.log"]))]);
        let a = alvo(P, "app.{data}.log");
        let t = Instant::now();
        c.conferir(std::slice::from_ref(&a), dia(), t);
        let amanha = dia().mais(1);
        let r = c.c.resposta(&a, amanha, t);
        assert_eq!((r.situacao, r.nome), (Situacao::Verificando, None));
        // O de ontem é oferecido como outro dia, nunca como o de hoje.
        assert_eq!(
            c.c.outros(&a, amanha),
            [(dia(), "app.2026-01-02.log".into())]
        );
        c.conferir(std::slice::from_ref(&a), amanha, t);
        let r = c.c.resposta(&a, amanha, t);
        assert_eq!(r.situacao, Situacao::NaoEncontrado);
        assert_eq!(
            c.c.outros(&a, amanha),
            [(dia(), "app.2026-01-02.log".into())]
        );
    }

    #[test]
    fn um_erro_interno_nao_prende_a_pasta() {
        let c = Conferente::com(|_, _| panic!("de propósito"), || {});
        let a = alvo(P, "a.log");
        let t = Instant::now();
        c.conferir(std::slice::from_ref(&a), dia(), t);
        while !travar(&c.estado).andando.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let r = c.resposta(&a, dia(), t);
        assert_eq!(r.situacao, Situacao::Falhou(Falha::SemResposta));
    }

    #[test]
    fn pastas_de_verdade() {
        let pasta = tempfile::tempdir().unwrap();
        std::fs::write(pasta.path().join("a.log"), "").unwrap();
        std::fs::create_dir(pasta.path().join("b.log")).unwrap();
        let mut nomes = Vec::new();
        listar_no_windows(pasta.path(), &mut |n| nomes.push(n.to_owned())).unwrap();
        assert_eq!(nomes, ["a.log"], "uma pasta não é um log");
        let falha = |p: &Path| listar_no_windows(p, &mut |_| {}).unwrap_err();
        assert_eq!(falha(&pasta.path().join("nada")), Falha::PastaNaoExiste);
        assert_eq!(falha(&pasta.path().join("a.log")), Falha::PastaNaoExiste);
        let livre = (b'D'..=b'Z')
            .map(|l| PathBuf::from(format!(r"{}:\", char::from(l))))
            .find(|r| std::fs::metadata(r).is_err());
        if let Some(raiz) = livre {
            assert_eq!(falha(&raiz.join("logs")), Falha::SemUnidade);
        }
    }

    #[test]
    fn motivos_do_windows() {
        let de = |c| motivo(&io::Error::from_raw_os_error(c));
        assert_eq!(de(3), Falha::PastaNaoExiste);
        assert_eq!(de(5), Falha::SemAcesso);
        assert_eq!(de(1326), Falha::SemAcesso);
        // Caminho de rede não encontrado, nome de rede, tempo esgotado, sem conexão.
        for c in [51, 53, 55, 59, 64, 67, 121, 1231, 1232, 1222] {
            assert_eq!(de(c), Falha::SemResposta, "{c}");
        }
    }
}
