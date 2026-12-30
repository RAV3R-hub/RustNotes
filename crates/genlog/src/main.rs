//! Gera arquivos de log sintéticos, inclusive gigantes, para testes.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const USO: &str = "Uso: genlog <saida> --size <N>[KB|MB|GB] [--sparse]";
/// Tamanho de cada ponta preenchida com `--sparse`.
const PONTA: u64 = 1 << 20;

const MENSAGENS: [&str; 4] = [
    "conexão com o banco aberta",
    "resposta recebida do serviço de estoque",
    "tentativa de reenvio agendada",
    "tempo limite excedido ao consultar pagamento",
];

struct Args {
    saida: PathBuf,
    tamanho: u64,
    esparso: bool,
}

fn ler_tamanho(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_uppercase();
    let digitos = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let mult = match &s[digitos..] {
        "" => 1,
        "KB" => 1 << 10,
        "MB" => 1 << 20,
        "GB" => 1 << 30,
        _ => return None,
    };
    s[..digitos].parse::<u64>().ok()?.checked_mul(mult)
}

fn ler_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let (mut saida, mut tamanho, mut esparso) = (None, None, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--size" => {
                let v = args.next().ok_or("--size exige um valor")?;
                tamanho = Some(ler_tamanho(&v).ok_or(format!("tamanho inválido: {v}"))?);
            }
            "--sparse" => esparso = true,
            _ if a.starts_with("--") || saida.is_some() => {
                return Err(format!("argumento inesperado: {a}"));
            }
            _ => saida = Some(PathBuf::from(a)),
        }
    }
    Ok(Args {
        saida: saida.ok_or("falta o arquivo de saída")?,
        tamanho: tamanho.ok_or("falta --size")?,
        esparso,
    })
}

/// Monta a linha de número `n`, com relógio que avança 7 ms por linha.
fn montar_linha(linha: &mut Vec<u8>, n: u64) {
    let ms = n * 7;
    let (s, dia) = (ms / 1000, ms / 86_400_000 % 28 + 1);
    let nivel = ["INFO", "WARN", "ERROR"][(n % 3) as usize];
    linha.clear();
    writeln!(
        linha,
        "2026-12-{dia:02} {:02}:{:02}:{:02}.{:03} {nivel} [worker-{}] pedido={n:09} {}",
        s / 3600 % 24,
        s / 60 % 60,
        s % 60,
        ms % 1000,
        n % 16,
        MENSAGENS[(n / 3 % 4) as usize],
    )
    .expect("gravar em Vec não falha");
}

/// Grava linhas inteiras até não caber outra em `limite` bytes. Devolve a próxima linha.
fn gravar_linhas(w: &mut impl Write, limite: u64, mut n: u64) -> io::Result<u64> {
    let mut linha = Vec::with_capacity(160);
    let mut gravados = 0;
    loop {
        montar_linha(&mut linha, n);
        gravados += linha.len() as u64;
        if gravados > limite {
            return Ok(n);
        }
        w.write_all(&linha)?;
        n += 1;
    }
}

fn marcar_esparso(caminho: &Path) -> io::Result<()> {
    let saida = Command::new("fsutil")
        .args(["sparse", "setflag"])
        .arg(caminho)
        .output()?;
    if saida.status.success() {
        return Ok(());
    }
    let motivo = String::from_utf8_lossy(&saida.stdout).trim().to_owned();
    Err(io::Error::other(format!("fsutil falhou: {motivo}")))
}

fn gerar(args: &Args) -> io::Result<u64> {
    if args.esparso && args.tamanho < 2 * PONTA {
        return Err(io::Error::other("--sparse exige pelo menos 2MB"));
    }
    // `create_new` impede sobrescrever um log real por engano.
    let mut arquivo = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&args.saida)?;
    if args.esparso {
        drop(arquivo);
        marcar_esparso(&args.saida)?;
        arquivo = OpenOptions::new().write(true).open(&args.saida)?;
    }
    let mut w = BufWriter::with_capacity(1 << 20, arquivo);
    if args.esparso {
        let n = gravar_linhas(&mut w, PONTA, 0)?;
        w.seek(SeekFrom::Start(args.tamanho - PONTA))?;
        // Encerra a "linha" de zeros do meio, para o fim começar em uma linha limpa.
        w.write_all(b"\n")?;
        gravar_linhas(&mut w, PONTA - 1, n)?;
    } else {
        gravar_linhas(&mut w, args.tamanho, 0)?;
    }
    let arquivo: File = w.into_inner().map_err(|e| e.into_error())?;
    arquivo.sync_all()?;
    Ok(arquivo.metadata()?.len())
}

fn main() -> ExitCode {
    let args = match ler_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{USO}");
            return ExitCode::from(2);
        }
    };
    match gerar(&args) {
        Ok(n) => {
            println!("{}: {n} bytes", args.saida.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Não foi possível gerar {}: {e}", args.saida.display());
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_tamanhos() {
        assert_eq!(ler_tamanho("10GB"), Some(10 << 30));
        assert_eq!(ler_tamanho("5mb"), Some(5 << 20));
        assert_eq!(ler_tamanho("512"), Some(512));
        for ruim in ["", "GB", "1TB", "-1", "99999999999999GB"] {
            assert_eq!(ler_tamanho(ruim), None, "{ruim}");
        }
    }

    #[test]
    fn termina_na_ultima_linha_inteira() {
        let mut v = Vec::new();
        let linhas = gravar_linhas(&mut v, 100_000, 0).unwrap();
        assert!(v.len() <= 100_000 && v.len() > 100_000 - 1024);
        assert!(v.ends_with(b"\n"));
        assert_eq!(v.iter().filter(|b| **b == b'\n').count() as u64, linhas);
        let media = v.len() as u64 / linhas;
        assert!((85..=115).contains(&media), "média de {media} bytes");
    }

    #[test]
    fn exige_saida_e_tamanho() {
        let ler = |a: &[&str]| ler_args(a.iter().map(|s| s.to_string()));
        assert!(ler(&["a.log"]).is_err());
        assert!(ler(&["--size", "1MB"]).is_err());
        assert!(ler(&["a.log", "--size", "1MB", "--outro"]).is_err());
        assert!(
            ler(&["a.log", "--size", "1MB", "--sparse"])
                .unwrap()
                .esparso
        );
    }
}
