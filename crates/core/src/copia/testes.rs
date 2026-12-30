use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use proptest::prelude::*;

use super::*;
use crate::consulta::{Consulta, Padrao};
use crate::document::Document;
use crate::source::MemSource;

fn doc(bytes: &[u8], enc: TextEncoding) -> Document {
    Document::from_source(Arc::new(MemSource(bytes.to_vec())), Some(enc)).unwrap()
}

fn esperar_copiado(d: &mut Document) -> Copiado {
    let t = Instant::now();
    loop {
        if let Some(c) = d.copiado() {
            assert_eq!(d.copiando(), None);
            return c;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "demorou demais");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// O que saiu, ou por que não saiu nada.
#[derive(Debug, PartialEq)]
enum Saiu {
    Texto(String),
    Grande,
    FiltroIncompleto,
    Cancelado,
    Erro(String),
}

fn esperar(d: &mut Document) -> Saiu {
    match esperar_copiado(d) {
        Copiado::Texto { texto, .. } => Saiu::Texto(texto.to_string()),
        Copiado::Grande => Saiu::Grande,
        Copiado::FiltroIncompleto => Saiu::FiltroIncompleto,
        Copiado::Cancelado => Saiu::Cancelado,
        Copiado::Erro(e) => Saiu::Erro(e),
    }
}

fn trecho(de: (u64, usize), ate: (u64, usize)) -> Faixa {
    let ponto = |(linha, caractere)| Ponto { linha, caractere };
    Faixa {
        de: ponto(de),
        ate: ponto(ate),
        linhas_inteiras: false,
    }
}

fn linhas(de: u64, ate: u64) -> Faixa {
    Faixa {
        linhas_inteiras: true,
        ..trecho((de, 0), (ate, 0))
    }
}

fn copiar(d: &mut Document, faixa: Faixa) -> String {
    d.copiar(faixa);
    match esperar(d) {
        Saiu::Texto(texto) => texto,
        outro => panic!("não copiou: {outro:?}"),
    }
}

fn filtrar(d: &Document, texto: &str) {
    let c = Consulta {
        texto: texto.into(),
        ..Consulta::default()
    };
    d.set_filter(Some(Arc::new(Padrao::novo(&c, d.encoding()).unwrap())));
    let t = Instant::now();
    while !d.filter_status().unwrap().terminou {
        assert!(t.elapsed() < Duration::from_secs(20), "demorou demais");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn copia_o_original_com_as_quebras_do_arquivo() {
    let mut d = doc("um\x1B[0m\r\ndois ação\nfim".as_bytes(), TextEncoding::Utf8);
    // Na tela, o ESC aparece como um ponto.
    assert_eq!(
        copiar(&mut d, trecho((0, 1), (8, 7))),
        "m\x1B[0m\r\ndois aç"
    );
    let tudo = trecho((0, 0), (d.len(), 0));
    assert_eq!(copiar(&mut d, tudo), "um\x1B[0m\r\ndois ação\nfim");
    assert_eq!(copiar(&mut d, linhas(8, 8)), "dois ação\n");
    assert_eq!(copiar(&mut d, linhas(0, 20)), copiar(&mut d, tudo));
}

#[test]
fn o_bom_nao_e_copiado() {
    let mut d = Document::from_source(
        Arc::new(MemSource("\u{FEFF}oi\n".as_bytes().to_vec())),
        None,
    )
    .unwrap();
    assert_eq!(copiar(&mut d, trecho((0, 0), (u64::MAX, 0))), "oi\n");
    assert_eq!(copiar(&mut d, linhas(3, 3)), "oi\n");
}

#[test]
fn nul_vira_espaco_e_e_contado() {
    let mut d = doc(b"a\0\0b\n", TextEncoding::Utf8);
    d.copiar(trecho((0, 0), (5, 0)));
    let Copiado::Texto {
        texto,
        bytes,
        nulos,
    } = esperar_copiado(&mut d)
    else {
        panic!("não copiou");
    };
    assert_eq!((texto.to_string().as_str(), bytes, nulos), ("a  b\n", 5, 2));
}

#[test]
fn linha_dividida_na_tela_sai_inteira() {
    let longa = "ção ".repeat(40_000);
    let texto = format!("antes\n{longa}\ndepois\n");
    let mut d = doc(texto.as_bytes(), TextEncoding::Utf8);
    let partes = d.rows(6, 1000).unwrap();
    let meio = &partes[partes.len() / 2];
    assert!(meio.continuation);
    // Clicar na margem de uma parte do meio pega a linha toda.
    let copiada = copiar(&mut d, linhas(meio.offset, meio.offset));
    assert!(copiada == format!("{longa}\n"));
    let duas = copiar(&mut d, trecho((partes[1].offset, 3), (partes[3].offset, 5)));
    let esperado: String = [
        partes[1].text.chars().skip(3).collect::<String>(),
        partes[2].text.clone(),
        partes[3].text.chars().take(5).collect(),
    ]
    .concat();
    assert!(duas == esperado);
}

#[test]
fn acima_do_limite_nao_copia_nada() {
    let mut d = doc(&b"0123456789\n".repeat(100), TextEncoding::Utf8);
    let casos = [
        (trecho((0, 0), (0, 10)), 10, true),
        (trecho((0, 0), (11, 0)), 10, false),
        (linhas(0, 0), 11, true),
        (linhas(0, 11), 21, false),
    ];
    for (faixa, limite, cabe) in casos {
        d.copiar_ate(faixa, limite);
        let r = esperar(&mut d);
        assert_eq!(r != Saiu::Grande, cabe, "{faixa:?} {limite}: {r:?}");
    }
    // Com filtro, só as linhas filtradas contam.
    let mut d = doc(
        "sim\nnão 0123456789\n".repeat(100).as_bytes(),
        TextEncoding::Utf8,
    );
    filtrar(&d, "sim");
    let tudo = trecho((0, 0), (d.len(), 0));
    d.copiar_ate(tudo, 400);
    assert!(matches!(esperar(&mut d), Saiu::Texto(texto) if texto == "sim\n".repeat(100)));
    d.copiar_ate(tudo, 399);
    assert_eq!(esperar(&mut d), Saiu::Grande);
}

/// Cada `é` de Windows-1252 ocupa um byte no arquivo e dois no texto copiado.
#[test]
fn o_limite_vale_para_o_texto_convertido() {
    let mut d = doc(&[0xE9; 100], TextEncoding::Windows1252);
    let tudo = trecho((0, 0), (100, 0));
    d.copiar_ate(tudo, 200);
    assert!(matches!(esperar(&mut d), Saiu::Texto(texto) if texto == "é".repeat(100)));
    d.copiar_ate(tudo, 199);
    assert_eq!(esperar(&mut d), Saiu::Grande);
    let utf16: Vec<u8> = "a"
        .repeat(100)
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut d = doc(&utf16, TextEncoding::Utf16Le);
    d.copiar_ate(trecho((0, 0), (200, 0)), 100);
    assert!(matches!(esperar(&mut d), Saiu::Texto(texto) if texto.len() == 100));
}

#[test]
fn com_filtro_copia_so_as_linhas_filtradas() {
    let mut d = doc(b"a1\nb\na2\nb\na3 fim\nb\n", TextEncoding::Utf8);
    let tudo = trecho((0, 0), (d.len(), 0));
    filtrar(&d, "a");
    assert_eq!(copiar(&mut d, tudo), "a1\na2\na3 fim\n");
    // Do meio da primeira ao meio da última.
    assert_eq!(copiar(&mut d, trecho((0, 1), (10, 2))), "1\na2\na3");
    assert_eq!(copiar(&mut d, linhas(5, 10)), "a2\na3 fim\n");
    // Um trecho marcado antes do filtro pode começar em uma linha que ele esconde.
    assert_eq!(copiar(&mut d, trecho((3, 0), (8, 1))), "a2\n");
}

#[test]
fn linha_longa_filtrada_sai_inteira() {
    let longa = format!("sim {}", "x".repeat(700_000));
    let texto = format!("não\n{longa}\nnão\nsim\n");
    let mut d = doc(texto.as_bytes(), TextEncoding::Utf8);
    filtrar(&d, "sim");
    let tudo = trecho((0, 0), (d.len(), 0));
    let copiada = copiar(&mut d, tudo);
    assert!(copiada == format!("{longa}\nsim\n"));
    // Só o começo dela, mesmo que a linha toda passe do limite.
    d.copiar_ate(trecho((5, 0), (5, 3)), 10);
    assert!(matches!(esperar(&mut d), Saiu::Texto(texto) if texto == "sim"));
}

/// Só entrega o que vem depois de `livre` quando o teste deixa.
struct Presa {
    dados: Vec<u8>,
    livre: AtomicU64,
    lidos: AtomicU64,
}

impl ByteSource for Presa {
    fn len(&self) -> io::Result<u64> {
        Ok(self.dados.len() as u64)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let t = Instant::now();
        while offset >= self.livre.load(Ordering::Relaxed) {
            if t.elapsed() > Duration::from_secs(20) {
                return Err(io::Error::other("ninguém liberou"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let resto = &self.dados[(offset as usize).min(self.dados.len())..];
        let n = resto.len().min(buf.len());
        buf[..n].copy_from_slice(&resto[..n]);
        self.lidos.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

fn presa(tamanho: usize, livre: u64) -> Arc<Presa> {
    Arc::new(Presa {
        dados: b"0123456789abcde\n".repeat(tamanho / 16),
        livre: AtomicU64::new(livre),
        lidos: AtomicU64::new(0),
    })
}

#[test]
fn mostra_o_progresso_e_pode_ser_cancelada() {
    let f = presa(8 << 20, 4 << 20);
    let mut d = Document::da_rede(f.clone(), f.clone(), None).unwrap();
    d.copiar(trecho((0, 0), (8 << 20, 0)));
    let t = Instant::now();
    while d.copiando().unwrap() < 0.45 {
        assert!(t.elapsed() < Duration::from_secs(20), "demorou demais");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(d.copiando().unwrap() <= 0.5);
    assert!(d.copiado().is_none());
    d.cancelar_copia();
    f.livre.store(u64::MAX, Ordering::Relaxed);
    assert_eq!(esperar(&mut d), Saiu::Cancelado);
}

#[test]
fn na_rede_baixa_so_o_trecho() {
    let f = presa(64 << 20, u64::MAX);
    let mut d = Document::da_rede(f.clone(), f.clone(), None).unwrap();
    d.rows(0, 50).unwrap();
    let antes = f.lidos.load(Ordering::Relaxed);
    // O que está na tela já foi baixado.
    assert_eq!(copiar(&mut d, trecho((0, 3), (16, 2))), "3456789abcde\n01");
    assert_eq!(f.lidos.load(Ordering::Relaxed), antes);
    let de = 32 << 20;
    let copiada = copiar(&mut d, trecho((de, 0), (de + (2 << 20), 0)));
    assert_eq!(copiada.len(), 2 << 20);
    let baixado = f.lidos.load(Ordering::Relaxed) - antes;
    assert!(baixado <= (2 << 20) + 2 * BLOCO as u64, "baixou {baixado}");
    // Grande demais: recusa sem baixar nada.
    let antes = f.lidos.load(Ordering::Relaxed);
    d.copiar(trecho((0, 0), (64 << 20, 0)));
    assert_eq!(esperar(&mut d), Saiu::Grande);
    assert_eq!(f.lidos.load(Ordering::Relaxed), antes);
}

#[test]
fn filtro_que_nao_chegou_ao_trecho_e_recusado() {
    let f = presa(8 << 20, 1 << 20);
    let mut d = Document::from_source(f.clone(), None).unwrap();
    let c = Consulta {
        texto: "abc".into(),
        ..Consulta::default()
    };
    d.set_filter(Some(Arc::new(Padrao::novo(&c, d.encoding()).unwrap())));
    d.copiar(trecho((0, 0), (8 << 20, 0)));
    assert_eq!(esperar(&mut d), Saiu::FiltroIncompleto);
    f.livre.store(u64::MAX, Ordering::Relaxed);
}

#[test]
fn arquivo_que_encolheu_nao_copia_pela_metade() {
    struct Curta(u64);
    impl ByteSource for Curta {
        fn len(&self) -> io::Result<u64> {
            Ok(self.0)
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            let n = (1_000_000u64.saturating_sub(offset)).min(buf.len() as u64) as usize;
            buf[..n].fill(b'x');
            Ok(n)
        }
    }
    let mut d = Document::from_source(Arc::new(Curta(2_000_000)), None).unwrap();
    d.copiar(trecho((0, 0), (2_000_000, 0)));
    assert!(matches!(esperar(&mut d), Saiu::Erro(e) if e.contains("ficou menor")));
}

fn codificar(texto: &str, enc: TextEncoding) -> Vec<u8> {
    match enc {
        TextEncoding::Utf16Le => texto.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        TextEncoding::Utf16Be => texto.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        TextEncoding::Utf8 => texto.into(),
        TextEncoding::Windows1252 => texto.chars().map(|c| c as u8).collect(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// O que sai é sempre o pedaço do texto entre os dois pontos, com ou sem filtro.
    #[test]
    fn combina_com_o_texto_inteiro(
        pedacos in proptest::collection::vec(
            prop_oneof![
                4 => "[a-c é]{0,12}",
                2 => Just("\n".to_owned()),
                2 => Just("\r\n".to_owned()),
                1 => (1usize..60_000).prop_map(|n| "ab é".repeat(n / 4)),
            ],
            1..12,
        ),
        qual in 0usize..4,
        pontas in (any::<prop::sample::Index>(), any::<prop::sample::Index>()),
        colunas in (any::<prop::sample::Index>(), any::<prop::sample::Index>()),
        inteiras in any::<bool>(),
        com_filtro in any::<bool>(),
    ) {
        let enc = [
            TextEncoding::Utf8,
            TextEncoding::Utf16Le,
            TextEncoding::Utf16Be,
            TextEncoding::Windows1252,
        ][qual];
        let texto = pedacos.concat();
        let bytes = codificar(&texto, enc);
        prop_assume!(!bytes.is_empty());
        let mut d = doc(&bytes, enc);
        let linhas = d.rows(0, 100_000).unwrap();
        let ponto = |i: prop::sample::Index, c: prop::sample::Index| {
            let l = i.get(&linhas);
            let caractere = c.index(l.text.chars().count() + 1);
            Ponto { linha: l.offset, caractere }
        };
        let (a, b) = (ponto(pontas.0, colunas.0), ponto(pontas.1, colunas.1));
        let faixa = Faixa { de: a.min(b), ate: a.max(b), linhas_inteiras: inteiras };

        // O mesmo, feito do jeito óbvio.
        let byte = |p: Ponto| {
            let l = linhas.iter().find(|l| l.offset == p.linha).unwrap();
            let antes: String = l.text.chars().take(p.caractere).collect();
            p.linha as usize + codificar(&antes, enc).len()
        };
        let mut esperado = String::new();
        let mut pos = 0;
        for l in texto.split_inclusive('\n') {
            let n = codificar(l, enc).len();
            let (de, ate) = if inteiras {
                let dentro = pos + n > faixa.de.linha as usize && pos <= faixa.ate.linha as usize;
                if dentro { (pos, pos + n) } else { (pos, pos) }
            } else {
                (byte(faixa.de).clamp(pos, pos + n), byte(faixa.ate).clamp(pos, pos + n))
            };
            if !com_filtro || l.contains('c') {
                esperado += &enc.decodificar(&bytes[de..ate.max(de)]);
            }
            pos += n;
        }
        if com_filtro {
            filtrar(&d, "c");
        }
        let copiado = copiar(&mut d, faixa);
        prop_assert!(copiado == esperado, "{faixa:?}: {} e {}", copiado.len(), esperado.len());
    }
}
