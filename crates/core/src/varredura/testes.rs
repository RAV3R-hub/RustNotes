use super::*;
use crate::consulta::Consulta;
use crate::source::MemSource;
use proptest::prelude::*;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

fn padrao(t: &str, regex: bool, enc: TextEncoding) -> Padrao {
    let c = Consulta {
        texto: t.into(),
        regex,
        diferenciar_maiusculas: true,
    };
    Padrao::novo(&c, enc).unwrap()
}

/// Devolve posições fixas a cada leitura, com no máximo `por_leitura` bytes.
struct Aos(Vec<u8>, usize);
impl ByteSource for Aos {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.len() as u64)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let i = (offset as usize).min(self.0.len());
        let n = buf.len().min(self.0.len() - i).min(self.1);
        buf[..n].copy_from_slice(&self.0[i..i + n]);
        Ok(n)
    }
}

fn achar(fonte: &dyn ByteSource, enc: TextEncoding, ps: &[&Padrao], de: u64, ate: u64) -> Vec<u64> {
    let v = Varredura {
        fonte,
        enc,
        padroes: ps,
        registro: None,
        pulos: &[],
        datas_de: 0,
        conteudo: 0..fonte.len().unwrap(),
    };
    let mut achados = Vec::new();
    let nunca = AtomicBool::new(false);
    v.linhas(de, ate, &nunca, &mut |p| {
        achados.push(p);
        ControlFlow::Continue(())
    })
    .unwrap();
    achados
}

/// Referência simples, com tudo na memória.
fn direto(dados: &[u8], enc: TextEncoding, ps: &[&Padrao]) -> Vec<u64> {
    let mut inicios = vec![0];
    inicios.extend(newline_ends(dados, 0, enc));
    let n = dados.len() as u64;
    let mut achados = Vec::new();
    for (i, p) in inicios.iter().enumerate().filter(|(_, p)| **p < n) {
        let fim = inicios.get(i + 1).copied().unwrap_or(n);
        let linha = sem_quebra(&dados[*p as usize..fim as usize], enc);
        if ps.iter().all(|p| p.casa(linha)) {
            achados.push(*p);
        }
    }
    achados
}

fn conteudo() -> impl Strategy<Value = Vec<u8>> {
    let pedaco = prop_oneof![
        6 => "[abç \t]{0,12}\r?\n".prop_map(String::into_bytes),
        2 => prop::collection::vec(prop_oneof![Just(0u8), Just(b'\n'), Just(b'a'), any::<u8>()], 0..40),
        1 => ("[abç]{1,8}", 1usize..40_000).prop_map(|(s, n)| s.repeat(n).into_bytes()),
        1 => ("[ab]{0,5}\n", 1usize..20_000).prop_map(|(s, n)| s.repeat(n).into_bytes()),
    ];
    prop::collection::vec(pedaco, 0..12).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]
    #[test]
    fn trechos_nao_mudam_as_linhas(
        dados in conteudo(),
        por_leitura in prop_oneof![Just(usize::MAX), 1000usize..100_000],
        cortes in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
        texto in prop::sample::select(vec![
            "ab", "ç", "^a", "b$", "^$", "a*", r"\s", r"\Aa", r"b\z", r"\bab\b", "[^a]", r"a\s*b", r"\r",
        ]),
        dois in any::<bool>(),
        enc in prop::sample::select(vec![
            TextEncoding::Utf8, TextEncoding::Windows1252,
            TextEncoding::Utf16Le, TextEncoding::Utf16Be,
        ]),
    ) {
        let p = padrao(texto, true, enc);
        let q = padrao("b", false, enc);
        let ps: &[&Padrao] = if dois { &[&p, &q] } else { &[&p] };
        let n = dados.len() as u64;
        let esperado = direto(&dados, enc, ps);
        let fonte = Aos(dados, por_leitura);
        // Dividir o arquivo em intervalos quaisquer não repete nem perde linhas
        let mut pontos: Vec<u64> = cortes.iter().map(|c| c.index(n as usize + 1) as u64).collect();
        pontos.extend([0, n]);
        pontos.sort_unstable();
        let mut achados = Vec::new();
        for w in pontos.windows(2) {
            achados.extend(achar(&fonte, enc, ps, w[0], w[1]));
        }
        prop_assert_eq!(achados, esperado);
    }
}

/// Uma linha de 64 MB, com um termo no meio da divisa entre duas partes.
struct Gigante {
    termo_em: u64,
    maior_leitura: AtomicUsize,
}
const GIGANTE: u64 = 64 << 20;
impl ByteSource for Gigante {
    fn len(&self) -> io::Result<u64> {
        Ok(GIGANTE)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min((GIGANTE - offset.min(GIGANTE)) as usize);
        self.maior_leitura.fetch_max(buf.len(), Ordering::Relaxed);
        for (i, b) in buf[..n].iter_mut().enumerate() {
            let k = (offset + i as u64).wrapping_sub(self.termo_em);
            *b = b"timeout".get(k as usize).copied().unwrap_or(b'x');
        }
        Ok(n)
    }
}

#[test]
fn linha_gigante_usa_pouca_memoria_e_acha_na_divisa() {
    let p = padrao("timeout", false, TextEncoding::Utf8);
    for k in 1..4u64 {
        for ajuste in [3, 0, 7] {
            let g = Gigante {
                termo_em: k * JANELA as u64 - ajuste,
                maior_leitura: AtomicUsize::new(0),
            };
            assert_eq!(achar(&g, TextEncoding::Utf8, &[&p], 0, GIGANTE), [0]);
            assert!(g.maior_leitura.into_inner() <= JANELA);
        }
    }
    let nada = padrao("ausente", false, TextEncoding::Utf8);
    let g = Gigante {
        termo_em: 9,
        maior_leitura: AtomicUsize::new(0),
    };
    assert!(achar(&g, TextEncoding::Utf8, &[&nada], 0, GIGANTE).is_empty());
}

#[test]
fn dois_termos_em_partes_diferentes_da_linha_gigante() {
    let mut dados = vec![b'x'; 5 << 20];
    dados[100..104].copy_from_slice(b"erro");
    dados[(4 << 20)..(4 << 20) + 5].copy_from_slice(b"banco");
    let (a, b) = (
        padrao("erro", false, TextEncoding::Utf8),
        padrao("banco", false, TextEncoding::Utf8),
    );
    let fonte = MemSource(dados);
    assert_eq!(
        achar(&fonte, TextEncoding::Utf8, &[&a, &b], 0, 5 << 20),
        [0]
    );
}

struct Lenta;
impl ByteSource for Lenta {
    fn len(&self) -> io::Result<u64> {
        Ok(1 << 30)
    }
    fn read_at(&self, _: u64, buf: &mut [u8]) -> io::Result<usize> {
        std::thread::sleep(Duration::from_millis(10));
        buf.fill(b'x');
        Ok(buf.len())
    }
}

#[test]
fn cancelar_a_varredura() {
    let parar = AtomicBool::new(false);
    let p = padrao("ausente", false, TextEncoding::Utf8);
    let v = Varredura {
        fonte: &Lenta,
        enc: TextEncoding::Utf8,
        padroes: &[&p],
        registro: None,
        pulos: &[],
        datas_de: 0,
        conteudo: 0..1 << 30,
    };
    std::thread::scope(|s| {
        let t = s.spawn(|| v.linhas(0, 1 << 30, &parar, &mut |_| ControlFlow::Continue(())));
        std::thread::sleep(Duration::from_millis(50));
        let inicio = Instant::now();
        parar.store(true, Ordering::Relaxed);
        assert!(t.join().unwrap().unwrap().interrompida);
        assert!(inicio.elapsed() < Duration::from_secs(1));
    });
}

#[test]
fn informa_a_ultima_linha_sem_quebra() {
    let p = padrao("a", false, TextEncoding::Utf8);
    let ver = |t: &str, de| {
        let fonte = MemSource(t.as_bytes().to_vec());
        let n = t.len() as u64;
        let v = Varredura {
            fonte: &fonte,
            enc: TextEncoding::Utf8,
            padroes: &[&p],
            registro: None,
            pulos: &[],
            datas_de: 0,
            conteudo: 0..n,
        };
        let nunca = AtomicBool::new(false);
        let fim = v.linhas(de, n, &nunca, &mut |_| ControlFlow::Continue(()));
        fim.unwrap().incompleta
    };
    assert_eq!(ver("um\ndo", 0), Some(3));
    assert_eq!(ver("um\ndois\n", 0), None);
    assert_eq!(ver("sem quebra", 0), Some(0));
    assert_eq!(ver("um\ndo", 4), None); // a linha começa antes do intervalo
    assert_eq!(ver("", 0), None);
}

/// Referência simples para os critérios do cabeçalho, com tudo na memória.
fn direto_com_registro(dados: &[u8], enc: TextEncoding, r: &Registro, ps: &[&Padrao]) -> Vec<u64> {
    let sempre = padrao("", true, enc);
    let mut ultimo: Option<(u64, bool)> = None;
    let mut inicios = direto(dados, enc, &[&sempre]);
    let n = dados.len() as u64;
    inicios.push(n);
    let mut achados = Vec::new();
    for w in inicios.windows(2) {
        let linha = sem_quebra(&dados[w[0] as usize..w[1] as usize], enc);
        if let Some((_, casa)) = r.examinar(&Comeco::novo(linha, enc)) {
            ultimo = Some((w[0], casa));
        }
        let serve = ultimo.is_some_and(|(p, casa)| casa && w[0] - p <= ALCANCE);
        if serve && ps.iter().all(|p| p.casa(linha)) {
            achados.push(w[0]);
        }
    }
    achados
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]
    #[test]
    fn trechos_nao_mudam_o_periodo_nem_os_campos(
        texto in crate::logs_de_teste::em_ordem(120, 5000),
        enc in crate::logs_de_teste::codificacao(),
        por_leitura in prop_oneof![Just(usize::MAX), 1000usize..100_000],
        cortes in prop::collection::vec(any::<prop::sample::Index>(), 0..8),
        de in prop::option::of(0i64..200_000),
        campos in prop::sample::select(vec![
            ("", "", ""), ("100", "", ""), ("", "2001,2002", "as-1,as-2"), ("101,102", "", ""),
        ]),
        com_texto in any::<bool>(),
    ) {
        let dados = crate::logs_de_teste::codificar(&texto, enc);
        let inicio = crate::logs_de_teste::inicio();
        let r = Registro {
            formato: crate::cabecalho::Formato::Iso,
            de: de.map(|t| inicio + t),
            ate: Some(inicio + 250_000),
            campos: crate::criterio::Campos::ler(campos.0, campos.1, campos.2).unwrap(),
        };
        let p = padrao("ç", false, enc);
        let ps: &[&Padrao] = if com_texto { &[&p] } else { &[] };
        let n = dados.len() as u64;
        let esperado = direto_com_registro(&dados, enc, &r, ps);
        let fonte = Aos(dados, por_leitura);
        let v = Varredura {
            fonte: &fonte, enc, padroes: ps, registro: Some(&r), pulos: &[], datas_de: 0,
            conteudo: 0..n,
        };
        let mut pontos: Vec<u64> = cortes.iter().map(|c| c.index(n as usize + 1) as u64).collect();
        pontos.extend([0, n]);
        pontos.sort_unstable();
        let mut achados = Vec::new();
        let mut datas = None;
        let nunca = AtomicBool::new(false);
        for w in pontos.windows(2) {
            let fim = v.linhas(w[0], w[1], &nunca, &mut |p| {
                achados.push(p);
                ControlFlow::Continue(())
            }).unwrap();
            datas = Datas::juntar(datas, fim.datas);
        }
        prop_assert_eq!(achados, esperado);
        prop_assert!(!datas.unwrap().fora_de_ordem);
    }
}

#[test]
fn sem_cabecalho_por_mais_de_1_mb_nao_herda() {
    let log = crate::logs_de_teste::linha(0, 0, "") + "\n";
    let r = Registro {
        formato: crate::cabecalho::Formato::Iso,
        de: None,
        ate: None,
        campos: Default::default(),
    };
    let dados = (log + &"sem\n".repeat(300 << 10)).into_bytes();
    let esperado = direto_com_registro(&dados, TextEncoding::Utf8, &r, &[]);
    assert_eq!(*esperado.last().unwrap() / 4, ALCANCE / 4);
    let n = dados.len() as u64;
    let v = Varredura {
        fonte: &MemSource(dados),
        enc: TextEncoding::Utf8,
        padroes: &[],
        registro: Some(&r),
        pulos: &[],
        datas_de: 0,
        conteudo: 0..n,
    };
    for corte in [1, 5000, ALCANCE - 3, ALCANCE, ALCANCE + 9] {
        let mut achados = Vec::new();
        for (de, ate) in [(0, corte), (corte, n)] {
            v.linhas(de, ate, &AtomicBool::new(false), &mut |p| {
                achados.push(p);
                ControlFlow::Continue(())
            })
            .unwrap();
        }
        assert_eq!(achados, esperado, "{corte}");
    }
}

#[test]
fn datas_fora_de_ordem_sao_percebidas() {
    let data = |instante, fuso| Datas::de(Data { instante, fuso });
    let a = data(10_000, Some(-180));
    assert!(!a.seguidas_de(data(8000, None)).fora_de_ordem);
    assert!(a.seguidas_de(data(7999, None)).fora_de_ordem);
    // Várias inversões pequenas não podem somar uma grande.
    let b = a
        .seguidas_de(data(8500, None))
        .seguidas_de(data(7500, None));
    assert!(b.fora_de_ordem);
    let c = a.seguidas_de(data(11_000, None));
    assert!(!c.fuso_muda && c.seguidas_de(data(12_000, Some(0))).fuso_muda);
}

#[test]
fn pulos_dividem_o_intervalo() {
    let ver = |de, ate, pulos: &[(u64, u64)]| {
        let pulos: Vec<_> = pulos.iter().map(|(a, b)| *a..*b).collect();
        let partes = sem_pulos(de, ate, &pulos).into_iter();
        partes.map(|r| (r.start, r.end)).collect::<Vec<_>>()
    };
    assert_eq!(ver(0, 10, &[]), [(0, 10)]);
    assert_eq!(ver(0, 100, &[(0, 10), (50, 60)]), [(10, 50), (60, 100)]);
    assert_eq!(ver(20, 55, &[(0, 10), (50, 60)]), [(20, 50)]);
    assert_eq!(ver(5, 9, &[(0, 10)]), []);
    assert_eq!(ver(5, 5, &[]), []);
}
