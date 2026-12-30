use super::*;
use crate::consulta::{Consulta, Padrao};
use crate::encoding::TextEncoding;
use crate::source::{ByteSource, MemSource};
use proptest::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};

fn termo(t: &str) -> Padrao {
    let c = Consulta {
        texto: t.into(),
        ..Default::default()
    };
    Padrao::novo(&c, TextEncoding::Utf8).unwrap()
}

fn contar(v: &Varredura, limite: usize) -> Mutex<Contagem> {
    let mut c = Contagem::com_limite(limite);
    let nunca = AtomicBool::new(false);
    v.linhas(0, v.conteudo.end, &nunca, &mut |p| {
        c.registrar(p);
        ControlFlow::Continue(())
    })
    .unwrap();
    c.avancar(v.conteudo.end);
    Mutex::new(c)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn blocos_equivalem_a_guardar_cada_posicao(
        linhas in prop::collection::vec(("[abc]{0,3}", 1usize..9_000), 1..60),
        limite in prop::sample::select(vec![2usize, 4, 16, 1024]),
        primeira in 0u64..70, n in 0usize..70, onde in any::<prop::sample::Index>(),
    ) {
        let dados: Vec<u8> = linhas.iter()
            .flat_map(|(l, r)| [l.repeat(*r).into_bytes(), b"\n".to_vec()].concat()).collect();
        let total = dados.len() as u64;
        let fonte = MemSource(dados);
        let p = termo("ab");
        let v = Varredura { fonte: &fonte, enc: TextEncoding::Utf8, padroes: &[&p], registro: None, pulos: &[], datas_de: 0, conteudo: 0..total };
        let mut todas = Vec::new();
        let nunca = AtomicBool::new(false);
        v.linhas(0, total, &nunca, &mut |p| { todas.push(p); ControlFlow::Continue(()) }).unwrap();

        let c = contar(&v, limite);
        prop_assert_eq!(c.lock().unwrap().total(), todas.len() as u64);
        let esperado: Vec<u64> = todas.iter().copied().skip(primeira as usize).take(n).collect();
        prop_assert_eq!(posicoes(&v, &c, primeira, n).unwrap(), esperado);
        let offset = onde.index(total as usize + 1) as u64;
        let antes = todas.iter().filter(|p| **p < offset).count() as u64;
        prop_assert_eq!(numero_em(&v, &c, offset).unwrap(), Some(antes));

        // Voltar e examinar de novo dá o mesmo resultado
        let de = c.lock().unwrap().voltar(offset);
        prop_assert!(de <= offset);
        prop_assert!(c.lock().unwrap().total() <= antes);
        v.linhas(de, total, &nunca, &mut |p| {
            c.lock().unwrap().registrar(p);
            ControlFlow::Continue(())
        }).unwrap();
        c.lock().unwrap().avancar(total);
        prop_assert_eq!(posicoes(&v, &c, 0, usize::MAX).unwrap(), todas);
    }
}

#[test]
fn resultados_demais_nao_usam_mais_memoria() {
    let mut c = Contagem::new();
    for i in 0..100_000_000u64 {
        c.registrar(i * 107);
    }
    c.avancar(10_700_000_000);
    assert_eq!(c.total(), 100_000_000);
    assert!(c.memory_bytes() <= 4 << 20, "{}", c.memory_bytes());
}

#[test]
fn um_terabyte_respeita_o_limite() {
    let mut c = Contagem::new();
    let passo = 10 << 20;
    let n = (1u64 << 40) / passo;
    for i in 0..n {
        c.registrar(i * passo);
        c.avancar((i + 1) * passo);
        assert!(c.memory_bytes() <= 4 << 20);
    }
    for k in [0, 1, n / 3, n - 1] {
        let (bloco, primeira) = c.bloco_da(k).unwrap();
        assert!(bloco.contains(&(k * passo)) && primeira <= k, "{k}");
    }
    assert!(c.bloco_da(n).is_none());
}

/// 1 GB de linhas de 100 bytes; duas delas têm o termo. Conta os bytes lidos.
struct Rara(AtomicU64);
const GB: u64 = 1 << 30;
impl ByteSource for Rara {
    fn len(&self) -> io::Result<u64> {
        Ok(GB)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.0.fetch_add(buf.len() as u64, Ordering::Relaxed);
        for (i, b) in buf.iter_mut().enumerate() {
            let p = offset + i as u64;
            let especial = p / 100 == 5 || p / 100 == 10_000_000;
            *b = match p % 100 {
                99 => b'\n',
                k if k < 5 && especial => b"ERROR"[k as usize],
                _ => b'x',
            };
        }
        Ok(buf.len())
    }
}

#[test]
fn resultado_raro_nao_rele_o_arquivo() {
    let fonte = Rara(AtomicU64::new(0));
    let p = termo("error");
    let v = Varredura {
        fonte: &fonte,
        enc: TextEncoding::Utf8,
        padroes: &[&p],
        registro: None,
        pulos: &[],
        datas_de: 0,
        conteudo: 0..GB,
    };
    let c = Mutex::new(Contagem::new());
    for pos in [500, 1_000_000_000] {
        c.lock().unwrap().registrar(pos);
    }
    c.lock().unwrap().avancar(GB);
    assert_eq!(posicoes(&v, &c, 0, 50).unwrap(), [500, 1_000_000_000]);
    assert_eq!(numero_em(&v, &c, 900_000_000).unwrap(), Some(1));
    assert!(fonte.0.into_inner() < 1 << 20);
}

#[test]
fn numero_so_existe_no_que_ja_foi_examinado() {
    let fonte = MemSource(b"ab\nab\n".to_vec());
    let p = termo("ab");
    let v = Varredura {
        fonte: &fonte,
        enc: TextEncoding::Utf8,
        padroes: &[&p],
        registro: None,
        pulos: &[],
        datas_de: 0,
        conteudo: 0..6,
    };
    let c = Mutex::new(Contagem::new());
    c.lock().unwrap().registrar(0);
    c.lock().unwrap().avancar(3);
    assert_eq!(numero_em(&v, &c, 3).unwrap(), Some(1));
    assert_eq!(numero_em(&v, &c, 4).unwrap(), None);
    // A segunda linha existe no bloco, mas ainda não foi examinada
    assert_eq!(posicoes(&v, &c, 0, 9).unwrap(), [0]);
}
