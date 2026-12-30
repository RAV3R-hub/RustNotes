//! O arquivo temporário para onde o `.7z` é extraído.
//!
//! O Windows apaga o arquivo quando o último acesso fecha, mesmo se o programa for encerrado à
//! força. Só uma queda de energia pode deixar sobras, apagadas em uma abertura seguinte.

use std::collections::hash_map::RandomState;
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH,
    FILE_GENERIC_WRITE, FILE_SHARE_READ, GetDiskFreeSpaceExW,
};

use super::fila::Fila;
use crate::source::FileSource;

const PREFIXO: &str = "rustnotes-";
const SUFIXO: &str = ".tmp";
/// Uma sobra mais nova que isto pode ser de uma janela que está começando.
const IDADE_DA_SOBRA: Duration = Duration::from_secs(24 * 3600);

/// Melhor mostrar logo o progresso e o botão de cancelar.
const ESPERA_DO_COMECO: Duration = Duration::from_millis(300);

type EspacoLivre = dyn Fn(&Path) -> io::Result<u64> + Send + Sync;

/// Onde ficam os temporários.
#[derive(Clone)]
pub(crate) struct Local {
    pub pasta: PathBuf,
    livre: Arc<EspacoLivre>,
    /// Quanto quem abre espera pelo começo do texto.
    pub espera: Duration,
    /// As extrações que não podem acontecer juntas.
    pub fila: Arc<Fila>,
}

impl Local {
    pub fn novo(pasta: PathBuf) -> Self {
        Self {
            pasta,
            livre: Arc::new(espaco_livre),
            espera: ESPERA_DO_COMECO,
            fila: Arc::default(),
        }
    }

    pub fn padrao() -> Self {
        static FILA: LazyLock<Arc<Fila>> = LazyLock::new(Arc::default);
        Self {
            fila: FILA.clone(),
            ..Self::novo(std::env::temp_dir().join("RustNotes"))
        }
    }

    #[cfg(test)]
    pub fn com_espaco(
        pasta: PathBuf,
        livre: impl Fn(&Path) -> io::Result<u64> + Send + Sync + 'static,
    ) -> Self {
        Self {
            pasta,
            livre: Arc::new(livre),
            espera: ESPERA_DO_COMECO,
            fila: Arc::default(),
        }
    }

    pub fn livre(&self) -> io::Result<u64> {
        (self.livre)(&self.pasta)
    }
}

/// Espaço que este usuário ainda pode ocupar no disco da pasta, que pode não existir ainda.
pub(crate) fn espaco_livre(pasta: &Path) -> io::Result<u64> {
    let existe = pasta.ancestors().find(|p| p.is_dir()).unwrap_or(pasta);
    let caminho: Vec<u16> = existe.as_os_str().encode_wide().chain([0]).collect();
    let mut livre = 0;
    // SAFETY: `caminho` termina em zero, e os dois continuam vivos durante a chamada.
    let ok = unsafe { GetDiskFreeSpaceExW(caminho.as_ptr(), &mut livre, null_mut(), null_mut()) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(livre)
}

/// 32 algarismos hexadecimais.
pub(crate) fn nome_sorteado() -> String {
    let sorteio = || RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", sorteio(), sorteio())
}

pub(crate) struct Temporario {
    arquivo: File,
    caminho: PathBuf,
}

impl Temporario {
    /// O nome é sorteado. Nada do pacote entra nele.
    pub fn criar(pasta: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(pasta)?;
        if !e_pasta_de_verdade(pasta) {
            return Err(io::Error::other(format!(
                "{} deveria ser uma pasta comum",
                pasta.display()
            )));
        }
        let nome = format!("{PREFIXO}{}{SUFIXO}", nome_sorteado());
        let caminho = pasta.join(nome);
        // Outros programas podem ler, mas não alterar nem apagar. A gravação vai direto ao disco:
        // uma fila longa atrasaria outros programas e até a troca de quadros da janela.
        let arquivo = OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(FILE_GENERIC_WRITE | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_WRITE_THROUGH)
            .open(&caminho)?;
        Ok(Self { arquivo, caminho })
    }

    pub fn gravar(&mut self, dados: &[u8]) -> io::Result<()> {
        self.arquivo.write_all(dados)
    }

    /// Grava nesta posição. Depois de um erro, dá para tentar de novo no mesmo lugar.
    pub fn gravar_em(&self, mut pos: u64, mut dados: &[u8]) -> io::Result<()> {
        while !dados.is_empty() {
            match self.arquivo.seek_write(dados, pos)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => {
                    pos += n as u64;
                    dados = &dados[n..];
                }
            }
        }
        Ok(())
    }

    /// Um acesso só para leitura, que mantém o arquivo vivo.
    pub fn leitor(&self) -> io::Result<FileSource> {
        FileSource::open(&self.caminho)
    }
}

/// Uma junção levaria para fora da pasta temporária.
fn e_pasta_de_verdade(pasta: &Path) -> bool {
    std::fs::symlink_metadata(pasta).is_ok_and(|m| m.is_dir())
}

fn nome_do_programa(nome: &str) -> bool {
    let meio = nome
        .strip_prefix(PREFIXO)
        .and_then(|n| n.strip_suffix(SUFIXO));
    let hexa = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
    meio.is_some_and(|m| m.len() == 32 && m.bytes().all(hexa))
}

/// Apaga o que uma queda de energia deixou para trás.
pub fn limpar_sobras() {
    limpar(&Local::padrao().pasta, IDADE_DA_SOBRA);
}

pub(crate) fn limpar(pasta: &Path, idade: Duration) {
    if !e_pasta_de_verdade(pasta) {
        return;
    }
    for e in std::fs::read_dir(pasta).into_iter().flatten().flatten() {
        let velha = e.metadata().is_ok_and(|m| {
            let modificada = m.modified().ok().and_then(|t| t.elapsed().ok());
            m.is_file() && modificada.is_some_and(|t| t >= idade)
        });
        if !velha || !e.file_name().to_str().is_some_and(nome_do_programa) {
            continue;
        }
        // Sem compartilhar nada, só abre se ninguém estiver usando; ao fechar, apaga.
        let _ = OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(e.path());
    }
}
