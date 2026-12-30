use std::ops::ControlFlow;

use proptest::prelude::*;

use super::*;
use crate::cabecalho::Formato;
use crate::criterio::Campos;
use crate::encoding::TextEncoding;
use crate::logs_de_teste::{Fabricado, codificacao, codificar, em_ordem, inicio, linha};
use crate::source::{ByteSource, MemSource};

fn periodo(de: Option<i64>, ate: Option<i64>) -> Registro {
    Registro {
        formato: Formato::Iso,
        de,
        ate,
        campos: Campos::default(),
    }
}

fn varredura<'a>(
    fonte: &'a dyn ByteSource,
    enc: TextEncoding,
    r: &'a Registro,
    pulos: &'a [Range<u64>],
) -> Varredura<'a> {
    Varredura {
        fonte,
        enc,
        padroes: &[],
        registro: Some(r),
        pulos,
        datas_de: 0,
        conteudo: 0..fonte.len().unwrap(),
    }
}

fn achar(v: &Varredura) -> Vec<u64> {
    let mut achados = Vec::new();
    let nunca = AtomicBool::new(false);
    v.linhas(0, v.conteudo.end, &nunca, &mut |p| {
        achados.push(p);
        ControlFlow::Continue(())
    })
    .unwrap();
    achados
}

fn ver(v: &Varredura, r: &Registro, pontos: u64) -> Procura {
    procurar(v, r, pontos, &AtomicBool::new(false)).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]
    #[test]
    fn o_atalho_da_o_mesmo_que_a_leitura_inteira(
        texto in em_ordem(400, 3000),
        enc in codificacao(),
        pontos in 1u64..40,
        de in prop::option::of(-5000i64..900_000),
        duracao in prop::option::of(0i64..300_000),
    ) {
        let dados = codificar(&texto, enc);
        let fim = dados.len() as u64;
        let fonte = MemSource(dados);
        let de = de.map(|t| inicio() + t);
        let ate = duracao.map(|d| de.unwrap_or(inicio()) + d);
        let r = periodo(de, ate);
        let inteiro = varredura(&fonte, enc, &r, &[]);
        let Procura::Achou(t) = ver(&inteiro, &r, pontos) else {
            return Err(TestCaseError::fail("não achou"));
        };
        let pulos = [0..t.faixa.start, t.faixa.end..fim];
        let atalho = varredura(&fonte, enc, &r, &pulos);
        prop_assert_eq!(achar(&atalho), achar(&inteiro));
    }
}

#[test]
fn acha_o_periodo_em_10_gb_lendo_menos_de_2_mb() {
    let fonte = Fabricado::novo(100_000_000, |i| Some(i as i64));
    let de = inicio() + 40_000_000;
    let r = periodo(Some(de), Some(de + 1_000_000));
    let v = varredura(&*fonte, TextEncoding::Utf8, &r, &[]);
    let Procura::Achou(t) = ver(&v, &r, 64) else {
        panic!("não achou")
    };
    let (primeira, ultima) = (40_000_000 * 100, 41_000_000 * 100);
    assert!(t.faixa.start <= primeira && primeira - t.faixa.start < 1 << 20);
    assert!(t.faixa.end > ultima && t.faixa.end - ultima < 1 << 20);
    assert!(t.depois.is_some());
    let lidos = fonte.ler_lidos();
    assert!(lidos < 2 << 20, "{lidos}");
}

#[test]
fn percebe_desordem_fuso_e_falta_de_datas() {
    let r = periodo(Some(inicio() + 5000), None);
    let ver = |t: String| {
        let fonte = MemSource(t.into_bytes());
        let v = varredura(&fonte, TextEncoding::Utf8, &r, &[]);
        ver(&v, &r, 16)
    };
    let log = |tempos: &[i64]| -> String {
        let ls = tempos.iter().map(|t| linha(inicio() + t, 0, "") + "\n");
        ls.collect()
    };
    let faixa = |p| match p {
        Procura::Achou(t) => t.faixa,
        outra => panic!("{outra:?}"),
    };
    let tamanho = log(&[0]).len() as u64;
    assert_eq!(
        faixa(ver(log(&[0, 1000, 9000, 9500]))),
        tamanho..4 * tamanho
    );
    assert_eq!(ver(log(&[0, 9000, 1000, 9500])), Procura::Desordem);
    let fuso = log(&[0, 9000]) + &log(&[10_000]).replace("-0300", "-0200");
    assert_eq!(ver(fuso), Procura::FusoMuda);
    assert_eq!(ver("nada\n".repeat(50)), Procura::SemDatas);
    assert_eq!(ver(String::new()), Procura::SemDatas);
}

#[test]
fn interrompe() {
    let fonte = Fabricado::novo(100_000_000, |i| Some(i as i64));
    let r = periodo(Some(0), None);
    let v = varredura(&*fonte, TextEncoding::Utf8, &r, &[]);
    let p = procurar(&v, &r, 64, &AtomicBool::new(true)).unwrap();
    assert_eq!(p, Procura::Interrompida);
    assert_eq!(fonte.ler_lidos(), 0);
}
