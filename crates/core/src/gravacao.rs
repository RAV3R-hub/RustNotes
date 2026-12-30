//! Grava um arquivo escolhido por alguém, sem arriscar o que já existe.
//!
//! O texto vai para um parcial na mesma pasta. Só depois de estar no disco ele recebe o nome
//! final, e só substitui um arquivo que foi confirmado e que não está aberto aqui.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use same_file::Handle;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};

use crate::contagem::travar;
use crate::pacote::temporario::nome_sorteado;
use crate::source::Identidade;

/// Espaço que continua livre no disco.
pub(crate) const FOLGA_NO_DISCO: u64 = 1 << 30;
/// De quantos em quantos bytes conferir o espaço.
const INTERVALO_DO_ESPACO: u64 = 16 << 20;
/// Quanto juntar antes de gravar.
const ESPERA: usize = 1 << 20;
/// Com o que o parcial acrescenta, o nome ainda cabe nos 255 do Windows.
const NOME_NO_PARCIAL: usize = 180;

/// Um arquivo que alguma aba está usando.
pub(crate) struct Aberto {
    pub caminho: PathBuf,
    /// `None` se não deu para saber qual é o arquivo.
    pub arquivo: Option<Arc<(PathBuf, Identidade)>>,
}

static ABERTOS: Mutex<Vec<Weak<Aberto>>> = Mutex::new(Vec::new());

/// Protege o arquivo enquanto o resultado existir.
pub(crate) fn proteger(caminho: &Path, arquivo: Option<Arc<(PathBuf, Identidade)>>) -> Arc<Aberto> {
    let aberto = Arc::new(Aberto {
        caminho: std::path::absolute(caminho).unwrap_or_else(|_| caminho.to_owned()),
        arquivo,
    });
    let mut abertos = travar(&ABERTOS);
    abertos.retain(|a| a.strong_count() > 0);
    abertos.push(Arc::downgrade(&aberto));
    aberto
}

fn com_abertos<T>(f: impl FnOnce(&[Arc<Aberto>]) -> T) -> T {
    // Travado até o fim: assim, um arquivo que acabou de ser fechado nunca parece aberto.
    let guarda = travar(&ABERTOS);
    let abertos: Vec<_> = guarda.iter().filter_map(Weak::upgrade).collect();
    f(&abertos)
}

/// `existente` é o arquivo que tem este nome agora.
fn recusar_aberto(
    caminho: &Path,
    existente: Option<&Handle>,
    abertos: &[Arc<Aberto>],
) -> Result<(), String> {
    let minusculas = |p: &Path| p.to_string_lossy().to_lowercase();
    let nome = minusculas(caminho);
    let existente = match existente.map(|h| Identidade::de(h.as_file())) {
        Some(Err(e)) => return Err(format!("Não dá para substituir este arquivo: {e}")),
        Some(Ok(i)) => Some(i),
        None => None,
    };
    for a in abertos {
        let mesmo = match (existente, &a.arquivo) {
            (Some(e), Some(arquivo)) => arquivo.1 == e,
            (Some(_), None) => {
                return Err(
                    "Não dá para saber se este arquivo está aberto. Escolha um nome novo.".into(),
                );
            }
            (None, _) => false,
        };
        if mesmo || minusculas(&a.caminho) == nome {
            return Err("Este arquivo está aberto no RustNotes. Escolha outro nome.".into());
        }
    }
    Ok(())
}

/// Onde gravar. Se já existe um arquivo com este nome, é ele que alguém confirmou substituir.
pub struct Destino {
    caminho: PathBuf,
    substitui: Option<Handle>,
}

impl Destino {
    /// O erro é uma mensagem pronta para a tela.
    pub fn novo(caminho: &Path) -> Result<Self, String> {
        com_abertos(|abertos| Self::conferindo(caminho, abertos))
    }

    /// Gravar aqui apaga um arquivo que já existe.
    pub fn substitui(&self) -> bool {
        self.substitui.is_some()
    }

    /// O próprio arquivo editado. Quem salva é que confere e faz a troca.
    pub(crate) fn do_original(caminho: PathBuf) -> Self {
        Self {
            caminho,
            substitui: None,
        }
    }

    fn conferindo(caminho: &Path, abertos: &[Arc<Aberto>]) -> Result<Self, String> {
        let caminho = std::path::absolute(caminho).map_err(|e| e.to_string())?;
        if caminho.is_dir() {
            return Err("Já existe uma pasta com esse nome.".into());
        }
        let substitui = match Handle::from_path(&caminho) {
            Ok(h) => Some(h),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Não dá para substituir este arquivo: {e}")),
        };
        recusar_aberto(&caminho, substitui.as_ref(), abertos)?;
        Ok(Self { caminho, substitui })
    }

    fn mover(&mut self, parcial: &Path) -> Result<(), String> {
        let atual = match Handle::from_path(&self.caminho) {
            Ok(h) => Some(h),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Não dá para substituir este arquivo: {e}")),
        };
        com_abertos(|abertos| recusar_aberto(&self.caminho, atual.as_ref(), abertos))?;
        if atual.is_some() && atual != self.substitui {
            return Err("Já existe outro arquivo com esse nome.".into());
        }
        let substituir = atual.is_some();
        // O Windows não substitui um arquivo aberto, nem por nós.
        drop(atual);
        self.substitui = None;
        renomear(parcial, &self.caminho, substituir).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => "Já existe outro arquivo com esse nome.".into(),
            io::ErrorKind::CrossesDevices => "Escolha uma pasta no mesmo disco.".into(),
            _ => format!("Não foi possível usar esse nome: {e}"),
        })
    }
}

/// Sem `substituir`, falha se `para` já existe, mesmo que tenha surgido neste instante.
pub(crate) fn renomear(de: &Path, para: &Path, substituir: bool) -> io::Result<()> {
    let (de, para) = (para_o_windows(de), para_o_windows(para));
    let mut modo = MOVEFILE_WRITE_THROUGH;
    if substituir {
        modo |= MOVEFILE_REPLACE_EXISTING;
    }
    // SAFETY: os dois caminhos terminam em zero e continuam vivos durante a chamada.
    if unsafe { MoveFileExW(de.as_ptr(), para.as_ptr(), modo) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sem o limite de 260 caracteres. O caminho já é completo.
pub(crate) fn para_o_windows(caminho: &Path) -> Vec<u16> {
    let largo = caminho.as_os_str().encode_wide();
    let prefixo = match caminho.components().next() {
        Some(Component::Prefix(p)) => p.kind(),
        _ => return largo.chain([0]).collect(),
    };
    let (antes, pular) = match prefixo {
        Prefix::Disk(_) => (r"\\?\", 0),
        Prefix::UNC(..) => (r"\\?\UNC\", 2),
        _ => ("", 0),
    };
    let antes = antes.encode_utf16();
    antes.chain(largo.skip(pular)).chain([0]).collect()
}

/// Quantos parciais existem agora.
static PARCIAIS: AtomicUsize = AtomicUsize::new(0);

/// Ao encerrar o programa: espera os parciais das gravações canceladas serem apagados.
pub fn esperar_parciais(limite: Duration) {
    let inicio = Instant::now();
    while PARCIAIS.load(Ordering::Acquire) > 0 && inicio.elapsed() < limite {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Apaga o parcial, a não ser que ele tenha recebido o nome final.
struct Parcial(Option<PathBuf>);

impl Parcial {
    fn novo(caminho: PathBuf) -> Self {
        PARCIAIS.fetch_add(1, Ordering::AcqRel);
        Self(Some(caminho))
    }

    fn apagar(&self) {
        let Some(p) = &self.0 else {
            return;
        };
        // Um antivírus pode estar olhando o arquivo.
        for _ in 0..5 {
            match std::fs::remove_file(p) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => return,
            }
        }
    }
}

impl Drop for Parcial {
    fn drop(&mut self) {
        self.apagar();
        PARCIAIS.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) type EspacoLivre = Arc<dyn Fn(&Path) -> io::Result<u64> + Send + Sync>;

/// Uma gravação em andamento. Descartar apaga o que foi gravado.
pub(crate) struct Gravacao {
    // Antes do parcial, que só pode ser apagado depois de fechado.
    arquivo: File,
    parcial: Parcial,
    destino: Destino,
    pendente: Vec<u8>,
    bytes: u64,
    livre: EspacoLivre,
    ate_conferir: u64,
}

impl Gravacao {
    pub fn criar(destino: Destino, livre: EspacoLivre) -> io::Result<Self> {
        conferir_espaco(&livre, &destino.caminho)?;
        let nome = destino.caminho.file_name().unwrap_or_default();
        let curto: String = nome
            .to_string_lossy()
            .chars()
            .take(NOME_NO_PARCIAL)
            .collect();
        let nome = format!("{curto}.rustnotes-parcial-{}", nome_sorteado());
        let caminho = destino.caminho.with_file_name(nome);
        // Outros programas podem ler, mas não alterar nem apagar. A gravação vai direto ao disco:
        // uma fila longa atrasaria outros programas e até a troca de quadros da janela.
        let arquivo = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_WRITE_THROUGH)
            .open(&caminho)?;
        Ok(Self {
            arquivo,
            parcial: Parcial::novo(caminho),
            destino,
            pendente: Vec::with_capacity(ESPERA),
            bytes: 0,
            livre,
            ate_conferir: INTERVALO_DO_ESPACO,
        })
    }

    pub fn gravar(&mut self, mut dados: &[u8]) -> io::Result<()> {
        self.bytes += dados.len() as u64;
        while !dados.is_empty() {
            let n = dados.len().min(ESPERA - self.pendente.len());
            self.pendente.extend_from_slice(&dados[..n]);
            dados = &dados[n..];
            if self.pendente.len() == ESPERA {
                self.descarregar()?;
            }
        }
        Ok(())
    }

    fn descarregar(&mut self) -> io::Result<()> {
        let n = self.pendente.len() as u64;
        if self.ate_conferir < n {
            conferir_espaco(&self.livre, &self.destino.caminho)?;
            self.ate_conferir = INTERVALO_DO_ESPACO;
        }
        self.ate_conferir -= n;
        self.arquivo.write_all(&self.pendente)?;
        self.pendente.clear();
        Ok(())
    }

    /// Descarta o que já foi gravado.
    pub fn recomecar(&mut self) -> io::Result<()> {
        self.pendente.clear();
        self.bytes = 0;
        self.arquivo.set_len(0)?;
        self.arquivo.seek(SeekFrom::Start(0)).map(drop)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Onde os dados estão enquanto não têm o nome final.
    pub fn parcial(&self) -> &Path {
        self.parcial.0.as_deref().unwrap_or(&self.destino.caminho)
    }

    /// Volta quando o que foi gravado até aqui está no disco.
    pub fn sincronizar(&mut self) -> io::Result<()> {
        self.descarregar()?;
        self.arquivo.sync_all()
    }

    /// Volta quando tudo está no disco.
    pub fn fechar(mut self) -> io::Result<Pronta> {
        self.descarregar()?;
        self.arquivo.sync_all()?;
        Ok(Pronta {
            parcial: self.parcial,
            destino: self.destino,
        })
    }
}

fn conferir_espaco(livre: &EspacoLivre, caminho: &Path) -> io::Result<()> {
    let pasta = caminho.parent().unwrap_or(caminho);
    // Se não der para saber, um disco cheio ainda aparece como erro ao gravar.
    if livre(pasta).is_ok_and(|n| n < FOLGA_NO_DISCO) {
        return Err(io::ErrorKind::StorageFull.into());
    }
    Ok(())
}

/// Tudo já está no disco, e só falta o nome. Descartar apaga.
pub(crate) struct Pronta {
    parcial: Parcial,
    destino: Destino,
}

/// O nome não pôde ser usado. Com outro, não é preciso gravar de novo.
pub(crate) struct NaoConcluiu {
    pub pronta: Pronta,
    pub motivo: String,
}

impl Pronta {
    pub fn com_destino(self, destino: Destino) -> Self {
        Self { destino, ..self }
    }

    pub fn parcial(&self) -> &Path {
        self.parcial.0.as_deref().unwrap_or(&self.destino.caminho)
    }

    /// Outro já deu o nome final: não há mais o que apagar.
    pub fn entregar(mut self) {
        self.parcial.0 = None;
    }

    pub fn concluir(mut self) -> Result<PathBuf, Box<NaoConcluiu>> {
        let r = match &self.parcial.0 {
            Some(p) => self.destino.mover(p),
            None => Ok(()),
        };
        if let Err(motivo) = r {
            return Err(Box::new(NaoConcluiu {
                pronta: self,
                motivo,
            }));
        }
        self.parcial.0 = None;
        Ok(self.destino.caminho)
    }
}

#[cfg(test)]
mod testes;
