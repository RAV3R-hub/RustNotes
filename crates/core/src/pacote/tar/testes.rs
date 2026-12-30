use super::*;
use crate::pacote::listagem::{Catador, Listagem};
use proptest::prelude::*;
use std::sync::Arc;

/// Cabeçalho feito à mão, para casos que nenhum programa grava.
pub(crate) fn cabecalho(nome: &str, tamanho: &[u8], tipo: u8) -> [u8; BLOCO] {
    let mut b = [0; BLOCO];
    b[..nome.len()].copy_from_slice(nome.as_bytes());
    b[124..124 + tamanho.len()].copy_from_slice(tamanho);
    b[156] = tipo;
    b[257..265].copy_from_slice(b"ustar\x0000");
    somar(&mut b);
    b
}

fn somar(b: &mut [u8; BLOCO]) {
    b[148..156].fill(b' ');
    let soma: u32 = b.iter().map(|b| u32::from(*b)).sum();
    b[148..156].copy_from_slice(format!("{soma:06o}\0 ").as_bytes());
}

fn octal(n: u64) -> Vec<u8> {
    format!("{n:011o}\0").into_bytes()
}

fn listar(t: &[u8], pedaco: usize) -> (Vec<Entrada>, Option<String>) {
    let lista = Arc::<Listagem>::default();
    let mut c = Catador::novo(lista.clone());
    for p in t.chunks(pedaco) {
        c.trecho(p);
    }
    c.acabou(t.len() as u64);
    let a = lista.andamento();
    assert!(a.completa);
    let entradas = lista.entradas.read().unwrap().clone();
    (entradas, a.dano)
}

fn nomes(e: &[Entrada]) -> Vec<&str> {
    e.iter().map(|e| e.nome.as_str()).collect()
}

fn com_conteudo(b: [u8; BLOCO], conteudo: &[u8]) -> Vec<u8> {
    let mut v = b.to_vec();
    v.extend(conteudo);
    v.resize(v.len().next_multiple_of(BLOCO), 0);
    v
}

/// Uma linha do formato PAX, que começa com o próprio tamanho.
fn campo(chave_e_valor: &str) -> String {
    let resto = format!(" {chave_e_valor}\n");
    let mut n = resto.len() + 1;
    while n.to_string().len() + resto.len() != n {
        n += 1;
    }
    format!("{n}{resto}")
}

#[test]
fn nomes_longos_gnu_e_pax() {
    let longo = format!("{}/fim.log", "pasta".repeat(40));
    let mut gnu = ::tar::Builder::new(Vec::new());
    let mut h = ::tar::Header::new_gnu();
    h.set_size(3);
    gnu.append_data(&mut h, &longo, &b"gnu"[..]).unwrap();
    // Sem os dois blocos vazios do fim, para continuar com outros formatos
    let mut t = gnu.into_inner().unwrap();
    t.resize(t.len() - 2 * BLOCO, 0);

    let campos = campo("comment=a=b c") + &campo(&format!("path={longo}"));
    t.extend(com_conteudo(
        cabecalho("PaxHeaders/x", &octal(campos.len() as u64), b'x'),
        campos.as_bytes(),
    ));
    t.extend(com_conteudo(cabecalho("curto", &octal(3), b'0'), b"pax"));
    let mut u = cabecalho("fim.log", &octal(1), b'0');
    u[345..350].copy_from_slice(b"pasta");
    somar(&mut u);
    t.extend(com_conteudo(u, b"u"));
    for pedaco in [7, 512, 100_000] {
        let (e, dano) = listar(&t, pedaco);
        assert_eq!(nomes(&e), [&longo, &longo, "pasta/fim.log"]);
        assert_eq!(dano, None);
    }
}

#[test]
fn tamanhos_absurdos_nao_reservam_memoria() {
    // Um nome de 7 GB é pulado; aqui o pacote acaba antes.
    let mut t = cabecalho("././@LongLink", &octal(7 << 30), b'L').to_vec();
    t.extend(com_conteudo(cabecalho("a", &octal(1), b'0'), b"a"));
    let (e, dano) = listar(&t, 512);
    assert!(e.is_empty() && dano.unwrap().contains("incompleto"));
    // Tamanho binário que passa do limite
    let (e, dano) = listar(&cabecalho("a", &[0xFF; 12], b'0'), 512);
    assert!(e.is_empty() && dano.unwrap().contains("danificado"));
    // Mais de 8 GB, em binário
    let mut n = [0; 12];
    n[0] = 0x80;
    n[4..].copy_from_slice(&(20u64 << 30).to_be_bytes());
    let (e, dano) = listar(&cabecalho("grande", &n, b'0'), 512);
    assert_eq!(e[0].tamanho, Some(20 << 30));
    assert!(dano.unwrap().contains("incompleto"));
}

#[test]
fn soma_errada_para_a_lista_ali() {
    let mut t = com_conteudo(cabecalho("a", &octal(1), b'0'), b"a");
    let mut ruim = cabecalho("b", &octal(1), b'0');
    ruim[0] = b'c';
    t.extend(com_conteudo(ruim, b"b"));
    t.extend(com_conteudo(cabecalho("c", &octal(1), b'0'), b"c"));
    let (e, dano) = listar(&t, 512);
    assert_eq!(nomes(&e), ["a"]);
    assert!(dano.unwrap().contains("danificado"));
}

#[test]
fn o_que_nao_e_arquivo_tem_motivo() {
    use Impedimento::{Atalho, Esparso, Especial, Pasta};
    let mut esparso = cabecalho("esparso", &octal(3), b'S');
    esparso[482] = 1;
    somar(&mut esparso);
    let mut t = esparso.to_vec();
    let mut mapa = [0; BLOCO];
    mapa[504] = 1;
    t.extend(mapa);
    t.extend([0; BLOCO]); // o último bloco do mapa
    t.extend([1; BLOCO]); // conteúdo
    for (nome, tipo) in [
        ("pasta", b'5'),
        ("atalho", b'2'),
        ("duro", b'1'),
        ("disco", b'4'),
    ] {
        // Um tamanho sem conteúdo não pode deslocar o resto.
        t.extend(cabecalho(nome, &octal(9000), tipo));
    }
    t.extend(cabecalho("antiga/", &octal(0), 0));
    let pax = campo("GNU.sparse.major=1") + &campo("GNU.sparse.name=outro.log");
    let pax = pax + &campo("path=provisorio");
    t.extend(com_conteudo(
        cabecalho("PaxHeaders", &octal(pax.len() as u64), b'x'),
        pax.as_bytes(),
    ));
    t.extend(com_conteudo(cabecalho("curto", &octal(1), b'0'), b"x"));
    t.extend(com_conteudo(cabecalho("comum", &octal(1), b'7'), b"x"));
    t.extend([0; BLOCO * 2]);
    let (e, dano) = listar(&t, 1000);
    assert_eq!(dano, None);
    let vistos: Vec<_> = e.iter().map(|e| (&*e.nome, e.impedimento)).collect();
    assert_eq!(
        vistos,
        [
            ("esparso", Some(Esparso)),
            ("pasta", Some(Pasta)),
            ("atalho", Some(Atalho)),
            ("duro", Some(Atalho)),
            ("disco", Some(Especial)),
            ("antiga/", Some(Pasta)),
            ("outro.log", Some(Esparso)),
            ("comum", None),
        ]
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn lixo_nunca_derruba_o_programa(
        lixo in proptest::collection::vec(any::<u8>(), 0..5000),
        tamanho in proptest::collection::vec(any::<u8>(), 12),
        tipo in any::<u8>(),
        pedaco in 1..2000usize,
    ) {
        let t = [&cabecalho("a", &tamanho, tipo)[..], &lixo].concat();
        listar(&t, pedaco);
    }
}
