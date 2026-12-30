use super::*;
use crate::consulta::Consulta;
use crate::source::MemSource;
use proptest::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const UTF8: TextEncoding = TextEncoding::Utf8;

fn termo(t: &str) -> Arc<Padrao> {
    let c = Consulta {
        texto: t.into(),
        ..Default::default()
    };
    Arc::new(Padrao::novo(&c, UTF8).unwrap())
}

fn iniciar(fonte: Arc<dyn ByteSource>) -> (Tarefas, Arc<RwLock<LineIndex>>) {
    let indice = Arc::new(RwLock::new(LineIndex::new(0, UTF8)));
    let fim = fonte.len().unwrap();
    (
        Tarefas::iniciar(fonte, UTF8, 0..fim, indice.clone(), true, true),
        indice,
    )
}

fn esperar(cond: impl FnMut() -> bool) {
    esperar_ate(Duration::from_secs(10), cond);
}

fn esperar_ate(limite: Duration, mut cond: impl FnMut() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < limite, "demorou demais");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn saltar(t: &Tarefas, de: u64, s: Sentido) -> Salto {
    t.saltar(de, s);
    let mut r = None;
    esperar(|| {
        r = t.resultado_do_salto();
        r.is_some()
    });
    r.unwrap()
}

fn achou(posicao: u64, deu_a_volta: bool) -> Salto {
    Salto::Achou {
        posicao,
        deu_a_volta,
    }
}

/// 10 ms por leitura, linhas de 100 bytes. Confere se só uma leitura acontece por vez.
struct Lenta {
    tamanho: u64,
    lendo: AtomicUsize,
    maximo: AtomicUsize,
}
impl Lenta {
    fn nova(tamanho: u64) -> Arc<Self> {
        Arc::new(Self {
            tamanho,
            lendo: AtomicUsize::new(0),
            maximo: AtomicUsize::new(0),
        })
    }
}
impl ByteSource for Lenta {
    fn len(&self) -> io::Result<u64> {
        Ok(self.tamanho)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.lendo.fetch_add(1, Ordering::SeqCst) + 1;
        self.maximo.fetch_max(n, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(10));
        for (i, b) in buf.iter_mut().enumerate() {
            let p = offset + i as u64;
            *b = if p % 100 == 99 { b'\n' } else { b'x' };
        }
        self.lendo.fetch_sub(1, Ordering::SeqCst);
        Ok(buf.len())
    }
}

/// Cada leitura espera ser liberada pelo teste. Linhas de 100 bytes.
pub(crate) struct Porteira {
    tamanho: u64,
    /// Onde começou cada leitura e quantas já podem terminar.
    leituras: Mutex<(Vec<u64>, usize)>,
    mudou: Condvar,
}
impl Porteira {
    pub(crate) fn nova(tamanho: u64) -> Arc<Self> {
        Arc::new(Self {
            tamanho,
            leituras: Mutex::default(),
            mudou: Condvar::new(),
        })
    }

    /// Espera a leitura `n`, a partir de 1, começar.
    pub(crate) fn chegada(&self, n: usize) -> u64 {
        let l = self.leituras.lock().unwrap();
        let espera = Duration::from_secs(30);
        let r = self.mudou.wait_timeout_while(l, espera, |l| l.0.len() < n);
        *r.unwrap().0.0.get(n - 1).expect("não leu")
    }

    pub(crate) fn liberar(&self, ate: usize) {
        self.leituras.lock().unwrap().1 = ate;
        self.mudou.notify_all();
    }
}
impl ByteSource for Porteira {
    fn len(&self) -> io::Result<u64> {
        Ok(self.tamanho)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut l = self.leituras.lock().unwrap();
        l.0.push(offset);
        let esta = l.0.len();
        self.mudou.notify_all();
        // Se o teste falhar, ninguém libera: o limite evita que ele trave ao encerrar.
        let espera = Duration::from_secs(60);
        drop(self.mudou.wait_timeout_while(l, espera, |l| l.1 < esta));
        for (i, b) in buf.iter_mut().enumerate() {
            let p = offset + i as u64;
            *b = if p % 100 == 99 { b'\n' } else { b'x' };
        }
        Ok(buf.len())
    }
}

#[test]
fn encerrar_interrompe_a_leitura() {
    let (t, indice) = iniciar(Lenta::nova(1 << 30));
    esperar(|| indice.read().unwrap().indexed_to() > 0);
    let inicio = Instant::now();
    drop(t);
    assert!(inicio.elapsed() < Duration::from_secs(1));
    assert!(!indice.read().unwrap().is_finished());
}

#[test]
fn indexa_em_segundo_plano() {
    let (t, indice) = iniciar(Arc::new(MemSource(b"linha\n".repeat(500_000))));
    esperar(|| indice.read().unwrap().is_finished());
    assert_eq!(indice.read().unwrap().line_count(), 500_000);
    assert_eq!(t.erro_do_indice(), None);
}

struct Quebrada;
impl ByteSource for Quebrada {
    fn len(&self) -> io::Result<u64> {
        Ok(100)
    }
    fn read_at(&self, _: u64, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("disco removido"))
    }
}

/// Diz que tem 100 bytes, mas só tem 10: o arquivo encolheu durante a leitura.
struct Encolhida;
impl ByteSource for Encolhida {
    fn len(&self) -> io::Result<u64> {
        Ok(100)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        MemSource(vec![b'x'; 10]).read_at(offset, buf)
    }
}

#[test]
fn erros_ficam_disponiveis() {
    for (fonte, texto) in [
        (Arc::new(Quebrada) as Arc<dyn ByteSource>, "disco removido"),
        (Arc::new(Encolhida), "ficou menor"),
    ] {
        let (t, indice) = iniciar(fonte);
        esperar(|| t.erro_do_indice().is_some());
        assert!(t.erro_do_indice().unwrap().contains(texto));
        assert!(!indice.read().unwrap().is_finished());
        t.definir_filtro(Some(termo("x")));
        esperar(|| t.filtro().unwrap().erro.is_some());
        t.definir_busca(Some(termo("x")));
        assert!(matches!(saltar(&t, 0, Sentido::Proxima), Salto::Erro(_)));
    }
}

#[test]
fn conta_filtro_e_busca() {
    let texto: String = (0..30_000)
        .map(|i| format!("{} linha {i}\n", ["INFO", "ERROR"][i % 2]))
        .collect();
    let (t, _) = iniciar(Arc::new(MemSource(texto.into_bytes())));
    t.definir_filtro(Some(termo("error")));
    t.definir_busca(Some(termo("99")));
    esperar(|| t.filtro().unwrap().terminou && t.busca().unwrap().terminou);
    assert_eq!(t.filtro().unwrap().total, 15_000);
    // A busca só conta o que também passa no filtro: ímpares com "99"
    let esperado = (0..30_000).filter(|i| i % 2 == 1 && i.to_string().contains("99"));
    assert_eq!(t.busca().unwrap().total, esperado.count() as u64);
    t.definir_filtro(None);
    esperar(|| t.busca().unwrap().terminou);
    let esperado = (0..30_000).filter(|i| i.to_string().contains("99"));
    assert_eq!(t.busca().unwrap().total, esperado.count() as u64);
    assert!(t.filtro().is_none());
}

#[test]
fn continua_do_inicio() {
    let (t, _) = iniciar(Arc::new(MemSource(b"um\nerro\ndois\nerro\nfim\n".to_vec())));
    t.definir_busca(Some(termo("erro")));
    assert_eq!(saltar(&t, 0, Sentido::Proxima), achou(3, false));
    assert_eq!(saltar(&t, 4, Sentido::Proxima), achou(13, false));
    assert_eq!(saltar(&t, 14, Sentido::Proxima), achou(3, true));
    assert_eq!(saltar(&t, 13, Sentido::Anterior), achou(3, false));
    assert_eq!(saltar(&t, 3, Sentido::Anterior), achou(13, true));
    t.definir_busca(Some(termo("ausente")));
    assert_eq!(saltar(&t, 3, Sentido::Anterior), Salto::NaoAchou);
    assert_eq!(saltar(&t, 3, Sentido::Proxima), Salto::NaoAchou);
}

#[test]
fn procura_so_nas_linhas_filtradas() {
    let (t, _) = iniciar(Arc::new(MemSource(
        b"INFO x\nERROR x\nINFO x\nERROR y\n".to_vec(),
    )));
    t.definir_filtro(Some(termo("error")));
    t.definir_busca(Some(termo("x")));
    assert_eq!(saltar(&t, 0, Sentido::Proxima), achou(7, false));
    assert_eq!(saltar(&t, 8, Sentido::Proxima), achou(7, true));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn proxima_e_anterior_equivalem_a_uma_lista(
        linhas in prop::collection::vec("[ab]{0,3}", 1..200),
        repetir in prop::sample::select(vec![1usize, 500]),
        onde in any::<prop::sample::Index>(),
        contar_antes in any::<bool>(),
    ) {
        let texto: String = linhas.iter().map(|l| format!("{l}\n")).collect::<String>().repeat(repetir);
        let mut posicoes = Vec::new();
        let mut p = 0;
        for l in texto.lines() {
            if l.contains("ab") { posicoes.push(p); }
            p += l.len() as u64 + 1;
        }
        let de = onde.index(texto.len()) as u64;
        let (t, _) = iniciar(Arc::new(MemSource(texto.into_bytes())));
        t.definir_busca(Some(termo("ab")));
        // Com a contagem pronta, o salto usa outro caminho
        if contar_antes { esperar(|| t.busca().unwrap().terminou); }
        let depois = posicoes.iter().find(|p| **p >= de).map(|p| achou(*p, false));
        let volta = posicoes.first().map(|p| achou(*p, true));
        prop_assert_eq!(saltar(&t, de, Sentido::Proxima), depois.or(volta).unwrap_or(Salto::NaoAchou));
        let antes = posicoes.iter().rfind(|p| **p < de).map(|p| achou(*p, false));
        let volta = posicoes.last().map(|p| achou(*p, true));
        prop_assert_eq!(saltar(&t, de, Sentido::Anterior), antes.or(volta).unwrap_or(Salto::NaoAchou));
    }
}

#[test]
fn salto_passa_na_frente_e_so_uma_leitura_acontece() {
    let fonte = Lenta::nova(60 << 20);
    let (t, indice) = iniciar(fonte.clone());
    t.definir_filtro(Some(termo("x")));
    esperar(|| t.filtro().unwrap().total > 0);
    t.definir_busca(Some(termo("x")));
    let inicio = Instant::now();
    assert_eq!(saltar(&t, 1000, Sentido::Proxima), achou(1000, false));
    assert!(inicio.elapsed() < Duration::from_secs(1));
    assert!(!t.filtro().unwrap().terminou);
    // O que foi interrompido termina com os totais certos
    let linhas = (60u64 << 20).div_ceil(100);
    // São três varreduras completas de propósito lentas: o limite só detecta um travamento.
    esperar_ate(Duration::from_secs(60), || {
        t.busca().unwrap().terminou && indice.read().unwrap().is_finished()
    });
    assert_eq!(t.filtro().unwrap().total, linhas);
    assert_eq!(t.busca().unwrap().total, linhas);
    assert_eq!(indice.read().unwrap().line_count(), linhas);
    assert_eq!(fonte.maximo.load(Ordering::SeqCst), 1);
}

#[test]
fn trocar_o_termo_cancela() {
    let fonte = Porteira::nova(20 << 20);
    let (t, _) = iniciar(fonte.clone());
    fonte.chegada(1);
    for n in 1..=20 {
        // Com uma leitura no meio, trocar o termo não espera por ela.
        t.definir_filtro(Some(termo(&format!("termo {n}"))));
        fonte.liberar(n);
        // A leitura seguinte já é do termo novo, que começa do início.
        assert_eq!(fonte.chegada(n + 1), 0, "termo {n}");
    }
    t.definir_filtro(Some(termo("x")));
    fonte.liberar(usize::MAX);
    esperar(|| t.filtro().unwrap().terminou);
    assert_eq!(t.filtro().unwrap().total, (20u64 << 20).div_ceil(100));
}

#[test]
fn parar_e_continuar_o_indice() {
    let fonte = Porteira::nova(20 << 20);
    let (t, indice) = iniciar(fonte.clone());
    fonte.chegada(1);
    t.indexar(false);
    fonte.liberar(usize::MAX);
    // O passo que estava no meio termina, e não há outro para fazer.
    esperar(|| indice.read().unwrap().indexed_to() > 0);
    assert!(t.sem_trabalho());
    t.definir_filtro(Some(termo("x")));
    esperar(|| t.filtro().unwrap().terminou);
    assert!(t.sem_trabalho());
    assert_eq!(indice.read().unwrap().indexed_to(), PASSO_DO_INDICE);
    t.indexar(true);
    esperar(|| indice.read().unwrap().is_finished());
    assert_eq!(
        indice.read().unwrap().line_count(),
        (20u64 << 20).div_ceil(100)
    );
}

/// Conteúdo que pode crescer.
struct Crescente(RwLock<Vec<u8>>);
impl ByteSource for Crescente {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.read().unwrap().len() as u64)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let d = self.0.read().unwrap();
        let i = (offset as usize).min(d.len());
        let n = buf.len().min(d.len() - i);
        buf[..n].copy_from_slice(&d[i..i + n]);
        Ok(n)
    }
}

#[test]
fn linha_escrita_em_duas_partes_conta_uma_vez() {
    // (termo, total com a linha pela metade, total com ela completa)
    for (t0, antes, depois) in [("error", 0, 1), ("err", 1, 1), ("err$", 1, 0)] {
        for esperar_antes in [true, false] {
            let fonte = Arc::new(Crescente(RwLock::new(b"um\nERR".to_vec())));
            let (t, indice) = iniciar(fonte.clone());
            let c = Consulta {
                texto: t0.into(),
                regex: true,
                diferenciar_maiusculas: false,
            };
            t.definir_filtro(Some(Arc::new(Padrao::novo(&c, UTF8).unwrap())));
            if esperar_antes {
                esperar(|| t.filtro().unwrap().terminou);
                assert_eq!(t.filtro().unwrap().total, antes, "{t0}");
            }
            fonte.0.write().unwrap().extend(b"OR\nfim\n");
            t.crescer(13, true);
            esperar(|| t.filtro().unwrap().terminou && indice.read().unwrap().is_finished());
            assert_eq!(t.filtro().unwrap().total, depois, "{t0}");
            assert_eq!(indice.read().unwrap().line_count(), 3);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn crescer_em_pedacos_equivale_a_abrir_no_fim(
        pedacos in prop::collection::vec(("[ab\n]{0,12}", 1usize..4000), 1..12),
        esperar_cada in any::<bool>(),
    ) {
        let fonte = Arc::new(Crescente(RwLock::new(Vec::new())));
        let (t, indice) = iniciar(fonte.clone());
        t.definir_filtro(Some(termo("ab")));
        let mut tudo = String::new();
        for (p, n) in pedacos {
            tudo.push_str(&p.repeat(n));
            *fonte.0.write().unwrap() = tudo.clone().into_bytes();
            t.crescer(tudo.len() as u64, true);
            if esperar_cada { esperar(|| t.filtro().unwrap().terminou); }
        }
        esperar(|| t.filtro().unwrap().terminou && indice.read().unwrap().is_finished());
        let certo = tudo.lines().filter(|l| l.contains("ab")).count() as u64;
        prop_assert_eq!(t.filtro().unwrap().total, certo);
        prop_assert_eq!(indice.read().unwrap().line_count(), tudo.lines().count() as u64);
    }
}
