//! `.tar` e `.tar.gz` abertos como a janela abre.

use super::*;
use crate::pacote::tar::testes::cabecalho;

fn criar_tar(entradas: &[(&str, &[u8])]) -> Vec<u8> {
    let mut t = ::tar::Builder::new(Vec::new());
    for (nome, dados) in entradas {
        let mut h = ::tar::Header::new_gnu();
        h.set_size(dados.len() as u64);
        t.append_data(&mut h, nome, *dados).unwrap();
    }
    t.into_inner().unwrap()
}

fn abrir_lista(f: &tempfile::NamedTempFile, rede: bool) -> Pacote {
    match abrir_como(f.path(), rede).unwrap() {
        Conteudo::Lista(p) => *p,
        Conteudo::Texto(_) => panic!("abriu direto"),
    }
}

fn completar(p: &Pacote) -> AndamentoDaLista {
    p.continuar_lista();
    p.esperar_lista(Duration::from_secs(20), |_| false);
    let a = p.andamento_da_lista();
    assert!(a.completa, "{a:?}");
    a
}

fn conferir_entrada(p: &Pacote, i: usize, texto: &str) {
    let mut d = p.abrir(i).unwrap();
    assert!(d.em_pacote());
    d.set_filter(padrao("erro"));
    d.set_search(padrao("tempo=9"));
    let comum = gravar(texto.as_bytes());
    let comum = Document::open(comum.path()).unwrap();
    comum.set_filter(padrao("erro"));
    comum.set_search(padrao("tempo=9"));
    let pronto = |d: &Document| {
        let ok = |a: Option<crate::tarefas::Andamento>| a.is_some_and(|a| a.terminou);
        d.line_count().1 && ok(d.filter_status()) && ok(d.search_status())
    };
    d.resume_indexing();
    esperar("entrada", || {
        d.acompanhar().unwrap();
        pronto(&d) && pronto(&comum)
    });
    assert_eq!(d.len(), comum.len());
    assert_eq!(d.line_count(), comum.line_count());
    assert_eq!(d.filter_status(), comum.filter_status());
    assert_eq!(d.search_status(), comum.search_status());
    for topo in [0, d.len() / 2, d.end_top(30).unwrap()] {
        assert_eq!(d.rows(topo, 30).unwrap(), comum.rows(topo, 30).unwrap());
    }
    assert_eq!(d.dano(), None);
}

#[test]
fn entradas_equivalem_aos_originais() {
    let (a, b) = (log(60_000), log(90_000).replace("tempo", "tempo=9 t"));
    let t = criar_tar(&[
        ("a.log", a.as_bytes()),
        ("vazio.log", b""),
        ("pasta/b.log", b.as_bytes()),
    ]);
    for pacote in [comprimir(&t), t] {
        let f = gravar(&pacote);
        for rede in [false, true] {
            let p = abrir_lista(&f, rede);
            let l = completar(&p);
            assert!(l.dano.is_none() && l.progresso == 1.0);
            // De trás para a frente, e o mesmo arquivo duas vezes
            conferir_entrada(&p, 2, &b);
            conferir_entrada(&p, 0, &a);
            conferir_entrada(&p, 2, &b);
            assert_eq!(p.abrir(1).unwrap().len(), 0);
        }
        assert!(std::fs::read(f.path()).unwrap() == pacote);
    }
}

#[test]
fn a_lista_cresce_e_da_para_abrir_antes_do_fim() {
    let grande = log(1_500_000);
    let t = criar_tar(&[
        ("a.log", b"texto a\n"),
        ("grande.log", grande.as_bytes()),
        ("z.log", b"texto z\n"),
    ]);
    let f = gravar(&comprimir(&t));
    let p = abrir_lista(&f, true);
    let l = p.andamento_da_lista();
    assert!(!l.completa && !l.andando && l.progresso < 0.5, "{l:?}");
    assert_eq!(p.entradas().len(), 2);
    assert_eq!(p.unica(), None);
    assert_eq!(textos(&p.abrir(0).unwrap(), 0, 9), ["texto a"]);

    let mut d = p.abrir(1).unwrap();
    assert!(d.falta_texto() && !d.indexando());
    assert_eq!(textos(&d, 0, 1), ["0 INFO tempo=0"]);
    d.set_search(padrao("1499777 ERRO"));
    d.jump(0, Sentido::Proxima);
    let mut achado = None;
    esperar("achar", || {
        d.acompanhar().unwrap();
        achado = d.jump_result();
        achado.is_some()
    });
    assert!(matches!(
        achado,
        Some(Salto::Achou {
            deu_a_volta: false,
            ..
        })
    ));
    completar(&p);
    assert_eq!(p.entradas()[2].nome, "z.log");
    assert_eq!(textos(&p.abrir(2).unwrap(), 0, 9), ["texto z"]);
}

#[test]
fn com_um_arquivo_so_abre_direto() {
    let t = criar_tar(&[("a.log", b"texto a\n")]);
    for pacote in [t.clone(), comprimir(&t)] {
        assert_eq!(tudo(&mut texto_unico(&pacote).1), ["texto a"]);
    }
    let dentro = criar_tar(&[("a.gz", &comprimir(b"x"))]);
    assert!(erro(&comprimir(&dentro)).contains("outro pacote"));
    let em_zip = criar_zip(&[("a.tar", &t, Deflated)]);
    assert!(erro(&em_zip).contains("outro pacote"));
}

#[test]
fn cortado_lista_e_mostra_o_que_ha_antes() {
    let b = log(100_000);
    let t = criar_tar(&[
        ("a.log", b"texto a\n"),
        ("b.log", b.as_bytes()),
        ("c", b"c"),
    ]);
    let gz = comprimir(&t);
    for pacote in [&t[..t.len() / 2], &gz[..gz.len() / 2]] {
        let (_f, p) = lista(pacote);
        assert!(completar(&p).dano.unwrap().contains("incompleto"));
        assert_eq!(p.entradas().len(), 2);
        let mut a = p.abrir(0).unwrap();
        assert_eq!(tudo(&mut a), ["texto a"]);
        assert_eq!(a.dano(), None, "este está inteiro");
        let mut d = p.abrir(1).unwrap();
        terminar(&mut d);
        assert!(d.dano().unwrap().contains("incompleto"));
        assert!(d.len() > 100_000 && d.len() < b.len() as u64);
        assert_eq!(textos(&d, 0, 1), ["0 INFO tempo=0"]);
    }
}

#[test]
fn conferencia_errada_avisa_em_todos_os_arquivos() {
    let t = criar_tar(&[("a.log", b"texto a\n"), ("b.log", b"texto b\n")]);
    let mut gz = comprimir(&t);
    let n = gz.len();
    gz[n - 8] ^= 1;
    let (_f, p) = lista(&gz);
    esperar("conferir", || p.andamento_da_lista().dano.is_some());
    assert!(p.abrir(1).unwrap().dano().is_some());
}

#[test]
fn varios_membros_no_meio_de_um_tar() {
    let b = log(30_000);
    let t = criar_tar(&[("a.log", b"texto a\n"), ("b.log", b.as_bytes())]);
    let gz: Vec<u8> = t.chunks(70_001).flat_map(comprimir).collect();
    let (_f, p) = lista(&gz);
    completar(&p);
    conferir_entrada(&p, 1, &b);
}

#[test]
fn nomes_de_tar_nao_viram_caminho() {
    let mut t = Vec::new();
    for nome in ["../../x.log", "/etc/passwd", "C:\\y", "CON"] {
        t.extend(cabecalho(nome, b"00000000002\0", b'0'));
        t.extend(b"x\n");
        t.resize(t.len().next_multiple_of(512), 0);
    }
    let (_f, p) = lista(&t);
    let entradas = p.entradas();
    let nomes: Vec<_> = entradas.iter().map(|e| e.nome.as_str()).collect();
    assert_eq!(nomes, ["../../x.log", "/etc/passwd", "C:\\y", "CON"]);
    assert_eq!(tudo(&mut p.abrir(1).unwrap()), ["x"]);
}

#[test]
fn listas_enormes_param_no_limite() {
    let bloco = cabecalho("a", b"00000000000\0", b'0');
    let t = bloco.repeat(MAXIMO_DE_ENTRADAS + 10);
    for pacote in [comprimir(&t), t] {
        let (_f, p) = lista(&pacote);
        assert!(completar(&p).dano.unwrap().contains("demais"));
        assert_eq!(p.entradas().len(), MAXIMO_DE_ENTRADAS);
    }
}

#[test]
fn parar_e_continuar_a_lista() {
    let nomes: Vec<_> = (0..40_000).map(|i| format!("{i}.log")).collect();
    let entradas: Vec<_> = nomes.iter().map(|n| (&**n, n.as_bytes())).collect();
    let t = criar_tar(&entradas);
    for pacote in [comprimir(&t), t] {
        let f = gravar(&pacote);
        let caminho = f.path().to_owned();
        let acessos = Acessos::abrir(&caminho, false).unwrap();
        let formato = reconhecer(&acessos.comeco).unwrap();
        let p = Pacote::ler(&caminho, acessos, formato).unwrap();
        p.parar_lista();
        std::thread::sleep(Duration::from_millis(20));
        let antes = p.entradas().len();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(p.entradas().len(), antes);
        completar(&p);
        assert_eq!(p.entradas().len(), 40_000);
        assert_eq!(p.entradas()[39_999].nome, "39999.log");
        assert_eq!(tudo(&mut p.abrir(39_999).unwrap()), ["39999.log"]);
    }
}

#[test]
fn fechar_no_meio_da_lista_e_imediato() {
    let grande = log(1_500_000);
    let t = criar_tar(&[("a", b"a"), ("grande.log", grande.as_bytes())]);
    let f = gravar(&comprimir(&t));
    let p = abrir_como(f.path(), false).unwrap();
    let t = Instant::now();
    drop(p);
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "{:?}",
        t.elapsed()
    );
}

#[test]
fn na_vpn_da_para_navegar_em_um_tar_gz_enquanto_ele_e_baixado() {
    let texto = log(1_500_000);
    let t = criar_tar(&[("a.log", b"a\n"), ("b.log", texto.as_bytes())]);
    let pior = pior_salto_na_vpn(&t, 1, false);
    println!("pior salto: {pior:?}");
    assert!(pior < Duration::from_millis(1500), "{pior:?}");
}

#[test]
fn na_vpn_um_tar_abre_antes_de_a_lista_terminar() {
    let texto = log(40_000); // perto de 1 MB
    let nomes: Vec<_> = (0..60).map(|i| format!("{i}.log")).collect();
    let entradas: Vec<_> = nomes.iter().map(|n| (&**n, texto.as_bytes())).collect();
    let t = criar_tar(&entradas);
    let total = t.len() as u64;
    let (f, a, vpn) = pela_vpn(t, false);
    let p = Pacote::ler(f.path(), a, Formato::Tar).unwrap();
    p.esperar_lista(Duration::from_secs(5), |e| e.len() > 3);
    assert!(!p.andamento_da_lista().completa);
    let t = Instant::now();
    let d = p.abrir(2).unwrap();
    d.dar_prioridade();
    assert_eq!(textos(&d, 0, 1), ["0 INFO tempo=0"]);
    println!("primeira tela: {:?}", t.elapsed());
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    completar(&p);
    assert_eq!(p.entradas().len(), 60);
    let lidos = vpn.lidos.load(Ordering::Relaxed);
    println!("baixou {lidos} de {total} bytes");
    assert!(lidos < total / 10, "baixou {lidos} de {total} bytes");
}
