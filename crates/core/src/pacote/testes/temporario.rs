use std::io::BufRead;
use std::process::{Command, Stdio};

use super::*;
use crate::pacote::temporario::{Local, Temporario, limpar};

const DIA: Duration = Duration::from_secs(24 * 3600);

fn nomes(pasta: &Path) -> Vec<String> {
    let nome = |e: io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
    let mut n: Vec<_> = std::fs::read_dir(pasta).unwrap().map(nome).collect();
    n.sort();
    n
}

fn envelhecer(p: &Path) {
    let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() - 2 * DIA)
        .unwrap();
}

#[test]
fn o_temporario_some_quando_ninguem_mais_usa() {
    let dir = tempfile::tempdir().unwrap();
    let pasta = dir.path().join("RustNotes");
    let mut t = Temporario::criar(&pasta).unwrap();
    t.gravar(b"abc").unwrap();
    let leitor = t.leitor().unwrap();
    let mut buf = [0; 3];
    assert_eq!(leitor.read_at(0, &mut buf).unwrap(), 3);
    assert_eq!(&buf, b"abc");
    // Ninguém de fora consegue apagar nem alterar enquanto o programa usa.
    let caminho = pasta.join(&nomes(&pasta)[0]);
    assert!(std::fs::remove_file(&caminho).is_err());
    assert!(
        std::fs::OpenOptions::new()
            .write(true)
            .open(&caminho)
            .is_err()
    );
    let outro = Temporario::criar(&pasta).unwrap();
    assert_eq!(nomes(&pasta).len(), 2);
    drop((t, leitor));
    assert_eq!(nomes(&pasta).len(), 1);
    drop(outro);
    assert!(nomes(&pasta).is_empty());
}

#[test]
fn a_limpeza_so_apaga_sobras_do_programa() {
    let dir = tempfile::tempdir().unwrap();
    let pasta = dir.path().join("RustNotes");
    // Aberto há dias em outra janela.
    let em_uso = Temporario::criar(&pasta).unwrap();
    let usado = nomes(&pasta)[0].clone();
    let sobra = format!("rustnotes-{}.tmp", "d".repeat(32));
    let recente = format!("rustnotes-{}.tmp", "a".repeat(32));
    let parecidos = [
        "rustnotes-1.tmp".into(),
        format!("rustnotes-{}.tmp.log", "b".repeat(32)),
        format!("rustnotes-{}.tmp", "g".repeat(32)),
        format!("outro-{}.tmp", "b".repeat(32)),
    ];
    for n in parecidos.iter().chain([&sobra, &recente]) {
        std::fs::write(pasta.join(n), "x").unwrap();
    }
    for n in parecidos.iter().chain([&sobra]) {
        envelhecer(&pasta.join(n));
    }
    std::fs::create_dir(pasta.join(format!("rustnotes-{}.tmp", "c".repeat(32)))).unwrap();
    let antes = nomes(&pasta);
    limpar(&pasta, DIA);
    let depois = nomes(&pasta);
    assert!(depois.contains(&usado) && depois.contains(&recente));
    let sumiram: Vec<_> = antes.iter().filter(|n| !depois.contains(n)).collect();
    assert_eq!(sumiram, [&sobra]);
    // Mesmo sem exigir idade, o que está em uso fica.
    limpar(&pasta, Duration::ZERO);
    assert!(nomes(&pasta).contains(&usado) && !nomes(&pasta).contains(&recente));
    drop(em_uso);
}

#[test]
fn atalho_no_lugar_da_pasta_nao_e_seguido() {
    let dir = tempfile::tempdir().unwrap();
    let alvo = dir.path().join("alvo");
    let pasta = dir.path().join("RustNotes");
    std::fs::create_dir(&alvo).unwrap();
    let sobra = alvo.join(format!("rustnotes-{}.tmp", "a".repeat(32)));
    std::fs::write(&sobra, "x").unwrap();
    let juncao = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([&pasta, &alvo])
        .output();
    assert!(juncao.unwrap().status.success());
    assert!(Temporario::criar(&pasta).is_err());
    limpar(&pasta, Duration::ZERO);
    assert!(sobra.exists());
}

#[test]
fn informa_o_espaco_livre() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        Local::novo(dir.path().join("ainda-nao-existe"))
            .livre()
            .unwrap()
            > 0
    );
}

/// Não é um teste: é o processo que o teste abaixo encerra à força.
#[test]
#[ignore = "usado por encerrar_a_forca_nao_deixa_sobra"]
fn processo_com_temporario() {
    let Some(pasta) = std::env::var_os("RUSTNOTES_TESTE_PASTA") else {
        return;
    };
    let mut t = Temporario::criar(Path::new(&pasta)).unwrap();
    t.gravar(&[b'x'; 100_000]).unwrap();
    let _leitor = t.leitor().unwrap();
    println!("\npronto");
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn encerrar_a_forca_nao_deixa_sobra() {
    let dir = tempfile::tempdir().unwrap();
    let mut filho = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--nocapture", "processo_com_temporario"])
        .env("RUSTNOTES_TESTE_PASTA", dir.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let saida = io::BufReader::new(filho.stdout.take().unwrap());
    assert!(saida.lines().any(|l| l.unwrap() == "pronto"));
    assert_eq!(nomes(dir.path()).len(), 1);
    filho.kill().unwrap();
    filho.wait().unwrap();
    esperar("apagar", || nomes(dir.path()).is_empty());
}
