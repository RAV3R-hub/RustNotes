//! Leitura de bytes em qualquer posição de um arquivo.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Component, Path, Prefix};
use std::time::SystemTime;

use same_file::Handle;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_RANDOM_ACCESS, FILE_SHARE_READ, GetDriveTypeW,
    GetFileInformationByHandle,
};

/// `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`
const COMPARTILHAR_TUDO: u32 = 0x7;
/// `DRIVE_REMOTE`, na resposta de `GetDriveTypeW`.
const UNIDADE_DE_REDE: u32 = 4;

#[allow(clippy::len_without_is_empty)]
pub trait ByteSource: Send + Sync {
    fn len(&self) -> io::Result<u64>;
    /// Pode devolver menos bytes que o pedido; 0 significa fim do arquivo.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
    /// Quando o conteúdo mudou pela última vez, se der para saber.
    fn modificado(&self) -> Option<SystemTime> {
        None
    }
}

/// Qual é o arquivo, em qualquer caminho e sem mantê-lo aberto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identidade {
    volume: u32,
    numero: u64,
}

impl Identidade {
    pub(crate) fn de(arquivo: &File) -> io::Result<Self> {
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: o arquivo está aberto, e `i` continua viva durante a chamada.
        if unsafe { GetFileInformationByHandle(arquivo.as_raw_handle(), &mut i) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            volume: i.dwVolumeSerialNumber,
            numero: u64::from(i.nFileIndexHigh) << 32 | u64::from(i.nFileIndexLow),
        })
    }

    pub(crate) fn do_caminho(caminho: &Path) -> io::Result<Self> {
        Self::de(Handle::from_path(caminho)?.as_file())
    }

    /// Para testes.
    pub(crate) fn inventada(numero: u64) -> Self {
        Self { volume: 0, numero }
    }
}

/// Arquivo aberto só para leitura, sem impedir que outros programas o alterem.
pub struct FileSource(File);

impl FileSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::abrir(path, 0)
    }

    /// Sem a leitura antecipada do Windows. Em uma leitura longa pela rede, ela enche a fila da
    /// conexão, e a tela passa a esperar segundos por poucos bytes.
    pub fn open_da_rede(path: &Path) -> io::Result<Self> {
        Self::abrir(path, FILE_FLAG_RANDOM_ACCESS)
    }

    fn abrir(path: &Path, opcoes: u32) -> io::Result<Self> {
        OpenOptions::new()
            .read(true)
            .share_mode(COMPARTILHAR_TUDO)
            .custom_flags(opcoes)
            .open(path)
            .map(Self)
    }

    /// Impede que outros programas alterem, renomeiem ou apaguem o arquivo enquanto isto existir.
    /// Falha se algum já o abriu para gravar.
    pub(crate) fn travar(path: &Path) -> io::Result<Self> {
        let mut opcoes = OpenOptions::new();
        let opcoes = opcoes.read(true).share_mode(FILE_SHARE_READ);
        opcoes.open(path).map(Self)
    }

    pub(crate) fn arquivo(&self) -> &File {
        &self.0
    }

    /// Permite saber se um caminho ainda leva a este mesmo arquivo.
    pub(crate) fn identidade(&self) -> io::Result<Identidade> {
        Identidade::de(&self.0)
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.metadata()?.len())
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.0.seek_read(buf, offset)
    }

    fn modificado(&self) -> Option<SystemTime> {
        self.0.metadata().ok()?.modified().ok()
    }
}

/// O caminho é de um compartilhamento ou de uma unidade mapeada?
pub fn em_rede(caminho: &Path) -> bool {
    let Ok(completo) = std::path::absolute(caminho) else {
        return false;
    };
    let Some(Component::Prefix(p)) = completo.components().next() else {
        return false;
    };
    match p.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
        Prefix::Disk(letra) | Prefix::VerbatimDisk(letra) => {
            let raiz = [u16::from(letra), u16::from(b':'), u16::from(b'\\'), 0];
            // SAFETY: `raiz` termina em zero e continua viva durante a chamada.
            unsafe { GetDriveTypeW(raiz.as_ptr()) == UNIDADE_DE_REDE }
        }
        _ => false,
    }
}

/// Conteúdo em memória, para testes.
pub struct MemSource(pub Vec<u8>);

impl ByteSource for MemSource {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.len() as u64)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let inicio = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(self.0.len());
        let n = buf.len().min(self.0.len() - inicio);
        buf[..n].copy_from_slice(&self.0[inicio..inicio + n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn outro_programa_continua_gravando_e_pode_truncar() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "um\n").unwrap();
        let s = FileSource::open(&p).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(b"dois\n")
            .unwrap();
        assert_eq!(s.len().unwrap(), 8);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(0)
            .unwrap();
        assert_eq!(s.read_at(0, &mut [0; 4]).unwrap(), 0);
    }

    #[test]
    fn outro_programa_pode_apagar() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "um\n").unwrap();
        let _s = FileSource::open(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn reconhece_caminhos_de_rede() {
        assert!(em_rede(Path::new(r"\\servidor\pasta\a.log")));
        assert!(em_rede(Path::new(r"\\?\UNC\servidor\pasta\a.log")));
        assert!(!em_rede(&std::env::temp_dir().join("a.log")));
        assert!(!em_rede(Path::new("relativo.log")));
    }
}
