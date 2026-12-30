use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::AtomicU64;

use super::*;
use crate::document::Document;

fn livre(_: &Path) -> io::Result<u64> {
    Ok(u64::MAX)
}

fn gravar(destino: Destino, texto: &[u8]) -> Pronta {
    let mut g = Gravacao::criar(destino, Arc::new(livre)).unwrap();
    g.gravar(texto).unwrap();
    g.fechar().unwrap()
}

fn nomes(pasta: &Path) -> Vec<String> {
    let nome = |e: io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
    let mut nomes: Vec<_> = std::fs::read_dir(pasta).unwrap().map(nome).collect();
    nomes.sort();
    nomes
}

fn motivo(r: Result<PathBuf, Box<NaoConcluiu>>) -> (Pronta, String) {
    match r {
        Ok(p) => panic!("concluiu em {}", p.display()),
        Err(n) => (n.pronta, n.motivo),
    }
}

#[test]
fn o_nome_final_so_aparece_no_fim() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("novo.log");
    let destino = Destino::novo(&final_).unwrap();
    let mut g = Gravacao::criar(destino, Arc::new(livre)).unwrap();
    g.gravar(b"lixo").unwrap();
    g.recomecar().unwrap();
    for _ in 0..3 {
        g.gravar(&[b'x'; ESPERA + 1]).unwrap();
    }
    assert_eq!(g.bytes(), 3 * (ESPERA as u64 + 1));
    let [parcial] = &nomes(dir.path())[..] else {
        panic!("só o parcial deveria existir");
    };
    assert!(parcial.starts_with("novo.log.rustnotes-parcial-"));
    let feito = g.fechar().unwrap().concluir().ok().unwrap();
    assert_eq!(feito, final_);
    assert_eq!(nomes(dir.path()), ["novo.log"]);
    assert!(std::fs::read(&final_).unwrap() == [b'x'; ESPERA + 1].repeat(3));
}

#[test]
fn desistir_apaga_so_o_parcial() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("a.log");
    std::fs::write(&final_, "antigo").unwrap();
    let mut g = Gravacao::criar(Destino::novo(&final_).unwrap(), Arc::new(livre)).unwrap();
    g.gravar(b"novo").unwrap();
    drop(g);
    drop(gravar(Destino::novo(&final_).unwrap(), b"novo"));
    assert_eq!(nomes(dir.path()), ["a.log"]);
    assert_eq!(std::fs::read(&final_).unwrap(), b"antigo");
}

#[test]
fn substitui_o_que_foi_confirmado() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("a.log");
    std::fs::write(&final_, "antigo").unwrap();
    let pronta = gravar(Destino::novo(&final_).unwrap(), b"novo");
    assert_eq!(std::fs::read(&final_).unwrap(), b"antigo");
    assert!(pronta.concluir().is_ok());
    assert_eq!(std::fs::read(&final_).unwrap(), b"novo");
    assert_eq!(nomes(dir.path()), ["a.log"]);
}

#[test]
fn nao_substitui_outro_arquivo_que_tomou_o_nome() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("a.log");
    std::fs::write(&final_, "antigo").unwrap();
    let pronta = gravar(Destino::novo(&final_).unwrap(), b"novo");
    std::fs::rename(&final_, dir.path().join("guardado.log")).unwrap();
    std::fs::write(&final_, "de outro programa").unwrap();
    let (_pronta, _) = motivo(pronta.concluir());
    assert_eq!(std::fs::read(&final_).unwrap(), b"de outro programa");
    let guardado = std::fs::read(dir.path().join("guardado.log")).unwrap();
    assert_eq!(guardado, b"antigo");
}

#[test]
fn um_nome_que_surge_no_meio_pede_outro_sem_refazer() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("a.log");
    let pronta = gravar(Destino::novo(&final_).unwrap(), b"novo");
    std::fs::write(&final_, "de outro programa").unwrap();
    let (pronta, porque) = motivo(pronta.concluir());
    assert!(porque.contains("Já existe"), "{porque}");
    let outro = dir.path().join("b.log");
    let feito = pronta
        .com_destino(Destino::novo(&outro).unwrap())
        .concluir();
    assert_eq!(feito.ok().unwrap(), outro);
    assert_eq!(std::fs::read(&final_).unwrap(), b"de outro programa");
    assert_eq!(std::fs::read(&outro).unwrap(), b"novo");
    assert_eq!(nomes(dir.path()), ["a.log", "b.log"]);
}

#[test]
fn se_o_confirmado_sumiu_o_nome_esta_livre() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("a.log");
    std::fs::write(&final_, "antigo").unwrap();
    let pronta = gravar(Destino::novo(&final_).unwrap(), b"novo");
    std::fs::rename(&final_, dir.path().join("b.log")).unwrap();
    assert!(pronta.concluir().is_ok());
    assert_eq!(std::fs::read(&final_).unwrap(), b"novo");
}

#[test]
fn recusa_um_arquivo_aberto_por_qualquer_caminho() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("a.log");
    std::fs::write(&log, "linha\n").unwrap();
    let outro = dir.path().join("mesmo.log");
    std::fs::hard_link(&log, &outro).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let voltas = dir.path().join("sub").join("..").join("A.LOG");
    let aberto = Document::open(&log).unwrap();
    for p in [&log, &outro, &voltas] {
        let e = Destino::novo(p).err().expect("deveria recusar");
        assert!(e.contains("está aberto"), "{e}");
    }
    // Mesmo sem o arquivo, o nome é de uma aba.
    std::fs::remove_file(&log).unwrap();
    assert!(Destino::novo(&log).is_err());
    drop(aberto);
    assert!(Destino::novo(&log).is_ok() && Destino::novo(&outro).is_ok());
}

#[test]
fn recusa_no_fim_o_que_foi_aberto_durante_a_gravacao() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("a.log");
    std::fs::write(&final_, "antigo\n").unwrap();
    let pronta = gravar(Destino::novo(&final_).unwrap(), b"novo");
    let _aberto = Document::open(&final_).unwrap();
    let (_pronta, porque) = motivo(pronta.concluir());
    assert!(porque.contains("está aberto"), "{porque}");
    assert_eq!(std::fs::read(&final_).unwrap(), b"antigo\n");
}

#[test]
fn sem_identidade_so_aceita_um_nome_novo() {
    let dir = tempfile::tempdir().unwrap();
    // Outro programa não deixa nem consultar este arquivo.
    let preso = dir.path().join("preso.log");
    let _dono = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(&preso)
        .unwrap();
    assert!(Destino::novo(&preso).is_err());
    assert!(Destino::novo(dir.path()).is_err(), "é uma pasta");

    let antigo = dir.path().join("antigo.log");
    std::fs::write(&antigo, "antigo").unwrap();
    let na_rede = Aberto {
        caminho: PathBuf::from(r"X:\pasta\aberto.log"),
        arquivo: None,
    };
    let abertos = [Arc::new(na_rede)];
    assert!(Destino::conferindo(&antigo, &abertos).is_err());
    assert!(Destino::conferindo(&dir.path().join("novo.log"), &abertos).is_ok());
    assert!(Destino::conferindo(Path::new(r"x:\PASTA\aberto.log"), &abertos).is_err());
}

#[test]
fn para_antes_de_encher_o_disco() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("a.log");
    std::fs::write(&final_, "antigo").unwrap();
    let cheio = |r: io::Result<()>| assert_eq!(r.unwrap_err().kind(), io::ErrorKind::StorageFull);
    let resta = |n: u64| Arc::new(move |_: &Path| Ok(n));
    let criar = |n| Gravacao::criar(Destino::novo(&final_).unwrap(), resta(n));
    cheio(criar(FOLGA_NO_DISCO - 1).map(drop));

    // Outro programa também grava, e o espaço vai acabando.
    let conferidas = AtomicU64::new(0);
    let acaba = move |_: &Path| {
        let vez = conferidas.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(FOLGA_NO_DISCO * (4 - vez) / 2)
    };
    let mut g = Gravacao::criar(Destino::novo(&final_).unwrap(), Arc::new(acaba)).unwrap();
    let mut gravados = 0;
    let r = loop {
        match g.gravar(&[0; ESPERA]) {
            Ok(()) => gravados += ESPERA as u64,
            Err(e) => break Err(e),
        }
    };
    cheio(r);
    assert!(gravados <= 2 * INTERVALO_DO_ESPACO + ESPERA as u64);
    drop(g);
    assert_eq!(nomes(dir.path()), ["a.log"]);
    assert_eq!(std::fs::read(&final_).unwrap(), b"antigo");
}

#[test]
fn caminhos_longos_e_nomes_longos() {
    let dir = tempfile::tempdir().unwrap();
    let mut pasta = dir.path().to_owned();
    for _ in 0..4 {
        pasta.push("p".repeat(80));
    }
    std::fs::create_dir_all(&pasta).unwrap();
    for nome in ["a.log".to_owned(), "ç".repeat(251) + ".log"] {
        let final_ = pasta.join(nome);
        assert!(
            gravar(Destino::novo(&final_).unwrap(), b"1")
                .concluir()
                .is_ok()
        );
        assert!(
            gravar(Destino::novo(&final_).unwrap(), b"2")
                .concluir()
                .is_ok()
        );
        assert_eq!(std::fs::read(&final_).unwrap(), b"2");
    }
    assert_eq!(nomes(&pasta).len(), 2);
}

#[test]
fn renomear_so_substitui_se_for_pedido() {
    let dir = tempfile::tempdir().unwrap();
    let (de, para) = (dir.path().join("de"), dir.path().join("para"));
    std::fs::write(&de, "novo").unwrap();
    std::fs::write(&para, "antigo").unwrap();
    let e = renomear(&de, &para, false).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&para).unwrap(), b"antigo");
    renomear(&de, &para, true).unwrap();
    assert_eq!(std::fs::read(&para).unwrap(), b"novo");
}

#[test]
fn caminhos_para_o_windows() {
    let ver = |p: &str| {
        let largo = para_o_windows(Path::new(p));
        String::from_utf16(largo.strip_suffix(&[0]).unwrap()).unwrap()
    };
    assert_eq!(ver(r"C:\a\b"), r"\\?\C:\a\b");
    assert_eq!(ver(r"\\s\p\b"), r"\\?\UNC\s\p\b");
    assert_eq!(ver(r"\\?\C:\a"), r"\\?\C:\a");
}
