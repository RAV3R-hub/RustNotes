use std::time::{Duration, Instant};

use proptest::prelude::*;
use proptest::sample::Index;

use super::*;
use crate::encoding::TextEncoding;
use crate::pacote::fluxo::testes::comprimir;
use crate::source::MemSource;

fn alvo(gz: &[u8]) -> Alvo {
    Alvo {
        faixa: 0..gz.len() as u64,
        metodo: Metodo::Gzip,
        esperado: None,
    }
}

/// Texto que comprime, mas não tem trechos iguais.
fn texto(linhas: usize) -> Vec<u8> {
    let t: String = (0..linhas)
        .map(|i| {
            format!(
                "{i} usuario={} tempo={}\n",
                i * 7919 % 1013,
                i * 104_729 % 99_991
            )
        })
        .collect();
    t.into_bytes()
}

fn pronta(gz: &[u8], passo: u64) -> (Passagem, Arc<dyn ByteSource>) {
    let fonte: Arc<dyn ByteSource> = Arc::new(MemSource(gz.to_vec()));
    let a = alvo(gz);
    let pontos = Pontos::com_passo(&a.faixa, 8 << 20, passo, u64::MAX);
    let p = Passagem::com_pontos(fonte.clone(), &a, 1, pontos).unwrap();
    p.iniciar(None, 0, None);
    p.pedir(u64::MAX);
    esperar("a passagem", || p.andamento().terminou);
    (p, fonte)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn ler_equivale_ao_texto_original(
        saltos in proptest::collection::vec((any::<Index>(), 1..200_000usize), 1..30),
    ) {
        let texto = texto(40_000);
        let (p, fonte) = pronta(&comprimir(&texto), 50_000);
        let leitor = p.leitor(fonte);
        for (onde, n) in saltos {
            let onde = onde.index(texto.len() + 1);
            let mut buf = vec![0; n];
            let k = leitor.read_at(onde as u64, &mut buf).unwrap();
            prop_assert_eq!(k, n.min(texto.len() - onde));
            prop_assert!(buf[..k] == texto[onde..onde + k]);
        }
    }
}

/// Conta as leituras que voltam atrás no pacote.
struct Voltas(MemSource, AtomicU64, AtomicU64);
impl ByteSource for Voltas {
    fn len(&self) -> io::Result<u64> {
        self.0.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.swap(offset, Ordering::Relaxed) > offset {
            self.2.fetch_add(1, Ordering::Relaxed);
        }
        self.0.read_at(offset, buf)
    }
}

#[test]
fn ler_em_sequencia_nao_recomeca() {
    let texto = texto(200_000);
    let gz = comprimir(&texto);
    let (p, _) = pronta(&gz, 300_000);
    let fonte = Arc::new(Voltas(MemSource(gz), AtomicU64::new(0), AtomicU64::new(0)));
    let leitor = p.leitor(fonte.clone());
    let mut buf = vec![0; 10_007];
    let mut lido = Vec::new();
    loop {
        match leitor.read_at(lido.len() as u64, &mut buf).unwrap() {
            0 => break,
            n => lido.extend_from_slice(&buf[..n]),
        }
    }
    assert!(lido == texto);
    // Os pontos ficam um pouco atrás do que já foi lido, no mesmo bloco de entrada
    let voltas = fonte.2.load(Ordering::Relaxed);
    assert!(voltas <= 1, "{voltas}");
}

fn esperar(o_que: &str, cond: impl Fn() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < Duration::from_secs(10), "demorou: {o_que}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn passagem_para_onde_foi_pedido_e_numera_as_linhas() {
    let texto = texto(300_000);
    let gz = comprimir(&texto);
    let fonte: Arc<dyn ByteSource> = Arc::new(MemSource(gz.clone()));
    let p = Passagem::preparar(fonte.clone(), &alvo(&gz), 64 << 10).unwrap();
    let indice = Arc::new(RwLock::new(LineIndex::new(0, TextEncoding::Utf8)));
    p.iniciar(Some(indice.clone()), 0, None);
    let comeco = p.feito();
    assert!((64 << 10..400_000).contains(&comeco), "{comeco}");
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(p.feito(), comeco);
    assert!(!p.andamento().andando);

    p.pedir(1_000_000);
    esperar("alcançar", || p.feito() >= 1_000_000);
    std::thread::sleep(Duration::from_millis(30));
    assert!(p.feito() < 1_300_000 && !p.andamento().terminou);

    p.pedir(u64::MAX);
    esperar("terminar", || {
        p.andamento().terminou && indice.read().unwrap().is_finished()
    });
    let a = p.andamento();
    assert_eq!((a.progresso, a.dano, a.erro), (1.0, None, None));
    assert_eq!(p.feito(), texto.len() as u64);
    assert_eq!(indice.read().unwrap().line_count(), 300_000);
}

/// Falha uma vez, depois de alguns bytes, como uma conexão que cai.
struct Cai(MemSource, AtomicBool);
impl ByteSource for Cai {
    fn len(&self) -> io::Result<u64> {
        self.0.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset > 500_000 && !self.1.swap(true, Ordering::Relaxed) {
            return Err(io::Error::from(io::ErrorKind::ConnectionReset));
        }
        self.0.read_at(offset, buf)
    }
}

#[test]
fn queda_da_conexao_permite_continuar() {
    let texto = texto(300_000);
    let gz = comprimir(&texto);
    let fonte = Arc::new(Cai(MemSource(gz.clone()), AtomicBool::new(false)));
    let p = Passagem::preparar(fonte, &alvo(&gz), 1).unwrap();
    let indice = Arc::new(RwLock::new(LineIndex::new(0, TextEncoding::Utf8)));
    p.iniciar(Some(indice.clone()), 0, None);
    p.pedir(u64::MAX);
    esperar("cair", || p.andamento().erro.is_some());
    let a = p.andamento();
    assert!(!a.terminou && !a.andando && a.dano.is_none());
    p.pedir(u64::MAX);
    esperar("terminar", || p.andamento().terminou);
    assert_eq!(p.andamento().dano, None);
    assert_eq!(p.feito(), texto.len() as u64);
}

/// Um pacote que nunca acaba: membros vazios, sem nenhum texto.
struct SemFim(Vec<u8>);
impl ByteSource for SemFim {
    fn len(&self) -> io::Result<u64> {
        Ok(u64::MAX / 2)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = self.0[(offset as usize + i) % self.0.len()];
        }
        Ok(buf.len())
    }
}

/// Um texto pequeno, muitos zeros ou blocos vazios, e outro texto.
struct ComVazio {
    antes: Vec<u8>,
    vazio: &'static [u8],
    depois: Vec<u8>,
    lidos: Arc<AtomicU64>,
}
const VAZIO: u64 = 64 << 20;
impl ByteSource for ComVazio {
    fn len(&self) -> io::Result<u64> {
        Ok(self.antes.len() as u64 + VAZIO + self.depois.len() as u64)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min((self.len()? - offset) as usize);
        for (i, b) in buf[..n].iter_mut().enumerate() {
            let p = offset + i as u64;
            let q = p.saturating_sub(self.antes.len() as u64);
            *b = match self.antes.get(p as usize) {
                Some(b) => *b,
                None if q < VAZIO => self.vazio[(q % self.vazio.len() as u64) as usize],
                None => self.depois[(q - VAZIO) as usize],
            };
        }
        self.lidos.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

#[test]
fn trecho_sem_texto_nao_prende_a_abertura_nem_a_leitura() {
    // Zeros entre dois membros do gzip; blocos vazios dentro de um deflate.
    let bloco = |ultimo: u8, t: &[u8]| {
        let n = t.len() as u16;
        let mut b = vec![ultimo];
        b.extend(n.to_le_bytes());
        b.extend((!n).to_le_bytes());
        b.extend(t);
        b
    };
    let casos = [
        (
            Metodo::Gzip,
            comprimir(b"um\n"),
            &[0][..],
            comprimir(b"dois\n"),
        ),
        (
            Metodo::Deflate,
            bloco(0, b"um\n"),
            &[0, 0, 0, 0xFF, 0xFF][..],
            // Alinha o tamanho do trecho vazio, que não é múltiplo de 5.
            [vec![0xFF; 1], bloco(1, b"dois\n")].concat(),
        ),
    ];
    for (metodo, antes, vazio, depois) in casos {
        let lidos = Arc::new(AtomicU64::new(0));
        let fonte: Arc<dyn ByteSource> = Arc::new(ComVazio {
            antes,
            vazio,
            depois,
            lidos: lidos.clone(),
        });
        let alvo = Alvo {
            faixa: 0..fonte.len().unwrap(),
            metodo,
            esperado: None,
        };
        let p = Passagem::preparar(fonte.clone(), &alvo, 64 << 10).unwrap();
        assert_eq!(p.amostra(), b"um\n");
        let na_abertura = lidos.load(Ordering::Relaxed);
        assert!(na_abertura < 4 << 20, "{metodo:?}: leu {na_abertura}");

        p.iniciar(None, 0, None);
        p.pedir(u64::MAX);
        esperar("a passagem", || p.andamento().terminou);
        assert_eq!((p.feito(), p.andamento().dano), (8, None));
        lidos.store(0, Ordering::Relaxed);
        let leitor = p.leitor(fonte);
        let mut buf = [0; 8];
        let mut n = 0;
        while n < 8 {
            n += leitor.read_at(n as u64, &mut buf[n..]).unwrap();
        }
        assert_eq!(&buf, b"um\ndois\n");
        let lidos = lidos.load(Ordering::Relaxed);
        assert!(lidos < 8 << 20, "{metodo:?}: leu {lidos}");
    }
}

#[test]
fn cancelar_nao_espera_um_pacote_sem_fim() {
    let com_texto = Arc::new(SemFim(comprimir(b"x\n")));
    let alvo = Alvo {
        faixa: 0..u64::MAX / 2,
        metodo: Metodo::Gzip,
        esperado: None,
    };
    let p = Passagem::preparar(com_texto, &alvo, 1).unwrap();
    p.iniciar(
        Some(Arc::new(RwLock::new(LineIndex::new(0, TextEncoding::Utf8)))),
        0,
        None,
    );
    p.pedir(u64::MAX);
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    drop(p);
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "{:?}",
        t.elapsed()
    );
}

#[test]
fn cortado_mostra_o_que_deu_e_vazio_explica() {
    let texto = texto(20_000);
    let gz = comprimir(&texto);
    let (p, fonte) = pronta(&gz[..gz.len() / 2], 50_000);
    assert!(p.andamento().dano.is_some());
    let mut buf = vec![0; texto.len()];
    let n = p.leitor(fonte).read_at(0, &mut buf).unwrap();
    assert_eq!(n as u64, p.feito());
    assert!(n > 100_000 && buf[..n] == texto[..n]);

    let cabecalho = &gz[..12];
    let fonte = Arc::new(MemSource(cabecalho.to_vec()));
    let r = Passagem::preparar(fonte, &alvo(cabecalho), 1);
    assert!(r.is_err());
}
