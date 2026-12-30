//! Salva o texto editado sem arriscar o original.
//!
//! O texto inteiro vai para um parcial, na mesma pasta, e só depois de estar no disco ele troca de
//! lugar com o original. Antes da troca, qualquer falha deixa o original como estava. O que
//! outro programa acrescentou ao original vai junto.

use std::fs::{File, FileTimes, Metadata, OpenOptions};
use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::os::windows::fs::{FileTimesExt, MetadataExt};
use std::os::windows::io::AsRawHandle;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetFileSecurityW, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED,
    SetFileSecurityW,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_ENCRYPTED,
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_SYSTEM, GetFileInformationByHandle, SetFileAttributesW,
};

use crate::contagem::travar;
use crate::edicao::Editado;
use crate::encoding::{TextEncoding, newline_ends};
use crate::fio::{self, Fio};
use crate::gravacao::{Destino, EspacoLivre, FOLGA_NO_DISCO, Gravacao, para_o_windows, renomear};
use crate::pacote::temporario::nome_sorteado;
use crate::solto::Soltavel;
use crate::source::{ByteSource, FileSource, Identidade};

/// Quanto do começo e do fim do original é comparado para saber se ele ainda é o mesmo.
const AMOSTRA: u64 = 4 << 10;
/// Par, para não cortar uma unidade de UTF-16.
const BLOCO: usize = 256 << 10;

/// O que as outras partes do programa sabem de um arquivo quando alguém começa a editar.
pub(crate) struct Original {
    pub caminho: PathBuf,
    pub identidade: Arc<(PathBuf, Identidade)>,
    /// O arquivo que foi aberto, mesmo que o nome já leve a outro.
    pub fonte: Arc<dyn ByteSource>,
    pub len: u64,
    comeco: Vec<u8>,
    fim: Vec<u8>,
    modificado: Option<SystemTime>,
}

/// Como o original estava em um certo instante.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Visto {
    len: u64,
    modificado: Option<SystemTime>,
}

/// O que alguém já confirmou, sabendo do que aconteceu com o original.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Aceito {
    /// As linhas novas ficam no fim do arquivo salvo.
    pub cresceu: bool,
    /// Outro programa pode ter alterado o arquivo neste instante.
    pub alterado: Option<SystemTime>,
}

/// Só salva se alguém confirmar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duvida {
    /// Chegaram estes bytes depois que a edição começou.
    Cresceu(u64),
    /// O tamanho é o mesmo, mas o arquivo foi gravado depois que a edição começou.
    Alterado(SystemTime),
}

pub(crate) enum Onde {
    NoOriginal(Aceito),
    Outro(Destino),
}

pub(crate) struct Pedido {
    pub texto: Editado,
    pub enc: TextEncoding,
    pub original: Arc<Original>,
    /// Só na rede, onde o Windows pode informar um tamanho antigo.
    pub solto: Option<Arc<Soltavel>>,
    pub livre: EspacoLivre,
    pub em: Pontos,
}

/// Onde os testes simulam uma falha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Passo {
    Conferido,
    Criado,
    NoMeio,
    Copiado,
    Travado,
    Acrescentado,
    Fechado,
    /// Uma falha aqui é a de um disco que não troca os dois arquivos de uma vez.
    TrocaUnica,
    OriginalRenomeado,
    Trocado,
}

pub(crate) type Pontos = Box<dyn Fn(Passo) -> io::Result<()> + Send>;

#[derive(Debug, PartialEq, Eq)]
pub struct Salvo {
    pub caminho: PathBuf,
    /// O arquivo que foi gravado.
    pub(crate) identidade: Option<Identidade>,
    pub bytes: u64,
    /// O que outro programa acrescentou ao original e foi mantido.
    pub acrescentados: u64,
    /// O que chegou no instante da troca e não deu para guardar.
    pub perdidos: u64,
    /// O original ficou também com este nome, porque não deu para apagar.
    pub sobra: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Salvamento {
    Pronto(Salvo),
    Confirmar(Duvida),
    Cancelado,
    /// O original continua como estava, a não ser que o motivo diga outra coisa.
    Erro {
        motivo: String,
        /// Salvar com outro nome resolveria.
        outro_nome: bool,
    },
}

#[derive(Default)]
struct Comum {
    parar: AtomicBool,
    trocando: AtomicBool,
    conferindo: AtomicBool,
    /// Em milésimos.
    feito: AtomicU64,
    resultado: Mutex<Option<Salvamento>>,
}

/// Um salvamento em andamento; ao ser descartado, cancela e aguarda.
pub struct Salvando {
    comum: Arc<Comum>,
    thread: Option<Fio>,
}

impl Salvando {
    pub(crate) fn iniciar(pedido: Pedido, onde: Onde) -> Self {
        let comum = Arc::new(Comum::default());
        let c = comum.clone();
        let thread = Some(fio::iniciar(move || {
            // Sem um resultado, a tela esperaria para sempre.
            let r = catch_unwind(AssertUnwindSafe(|| salvar(&pedido, onde, &c)));
            drop(pedido);
            *travar(&c.resultado) = Some(match r {
                Ok(Ok(salvo)) => Salvamento::Pronto(salvo),
                Ok(Err(Parada::Sem(s))) => *s,
                Err(_) => erro("erro interno", true),
            });
        }));
        Self { comum, thread }
    }

    /// De 0.0 a 1.0.
    pub fn progresso(&self) -> f32 {
        self.comum.feito.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// O texto já foi gravado, e cancelar não vale mais.
    pub fn terminando(&self) -> bool {
        self.comum.trocando.load(Ordering::Relaxed)
    }

    /// Na rede: o texto já foi gravado ao lado, e falta saber se o original parou de crescer.
    pub fn conferindo(&self) -> bool {
        self.comum.conferindo.load(Ordering::Relaxed)
    }

    /// Não espera. O resultado passa a ser `Cancelado`, se ainda der tempo.
    pub fn cancelar(&self) {
        self.comum.parar.store(true, Ordering::Relaxed);
    }

    /// Entrega o resultado uma única vez.
    pub fn resultado(&self) -> Option<Salvamento> {
        travar(&self.comum.resultado).take()
    }
}

impl Drop for Salvando {
    fn drop(&mut self) {
        self.cancelar();
        if let Some(t) = self.thread.take() {
            t.esperar();
        }
    }
}

/// Por que um salvamento termina antes da hora.
#[derive(Debug)]
enum Parada {
    Sem(Box<Salvamento>),
}

fn erro(motivo: impl Into<String>, outro_nome: bool) -> Salvamento {
    Salvamento::Erro {
        motivo: motivo.into(),
        outro_nome,
    }
}

fn parar(motivo: impl Into<String>, outro_nome: bool) -> Parada {
    Parada::Sem(erro(motivo, outro_nome).into())
}

impl From<io::Error> for Parada {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => parar(
                "Não há espaço no disco para uma cópia do arquivo e mais 1 GB livre.",
                true,
            ),
            io::ErrorKind::PermissionDenied => {
                parar("O Windows não deixou gravar nesta pasta.", true)
            }
            _ => parar(e.to_string(), true),
        }
    }
}

fn em_uso(e: &io::Error) -> bool {
    let codigo = e.raw_os_error().map(|c| c as u32);
    matches!(codigo, Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
}

impl Original {
    pub fn novo(
        identidade: Arc<(PathBuf, Identidade)>,
        fonte: Arc<dyn ByteSource>,
        len: u64,
    ) -> io::Result<Self> {
        let n = AMOSTRA.min(len);
        Ok(Self {
            caminho: identidade.0.clone(),
            comeco: ler(&*fonte, 0, n)?,
            fim: ler(&*fonte, len - n, n)?,
            modificado: fonte.modificado(),
            identidade,
            fonte,
            len,
        })
    }

    /// Falha se o que foi editado não está mais em `fonte`.
    fn conferir(&self, fonte: &dyn ByteSource) -> Result<Visto, Parada> {
        let perdeu = |como: &str| {
            let motivo = format!(
                "O arquivo original foi {como} por outro programa, e uma parte do texto não existe \
                 mais. Copie o que você escreveu e abra o arquivo de novo."
            );
            Err(parar(motivo, false))
        };
        // Antes do conteúdo: uma mudança durante a leitura aparece na próxima conferência.
        let modificado = fonte.modificado();
        let len = fonte.len()?;
        if len < self.len {
            return perdeu("truncado");
        }
        let n = self.comeco.len() as u64;
        if ler(fonte, 0, n)? != self.comeco || ler(fonte, self.len - n, n)? != self.fim {
            return perdeu("reescrito");
        }
        Ok(Visto { len, modificado })
    }

    /// O que alguém precisa confirmar antes de salvar por cima.
    fn duvida(&self, visto: Visto, aceito: Aceito) -> Option<Duvida> {
        if visto.len > self.len {
            return (!aceito.cresceu).then_some(Duvida::Cresceu(visto.len - self.len));
        }
        let m = visto.modificado.filter(|m| Some(*m) != self.modificado)?;
        (aceito.alterado != Some(m)).then_some(Duvida::Alterado(m))
    }

    /// Impede mudanças no arquivo e confere se ele ainda é o que foi aberto.
    fn travar(&self, caminho: &Path) -> Result<FileSource, Parada> {
        let trava = FileSource::travar(caminho).map_err(|e| self.nao_abriu(e))?;
        if trava.identidade()? != self.identidade.1 {
            return Err(substituido());
        }
        Ok(trava)
    }

    fn nao_abriu(&self, e: io::Error) -> Parada {
        match e.kind() {
            _ if em_uso(&e) => parar(
                "Outro programa está usando este arquivo. Se ele for salvo agora, o que esse \
                 programa gravar depois se perde.",
                true,
            ),
            io::ErrorKind::NotFound => parar("O arquivo original não está mais no lugar.", true),
            io::ErrorKind::PermissionDenied => {
                parar("Você não tem permissão para alterar este arquivo.", true)
            }
            _ => e.into(),
        }
    }
}

fn substituido() -> Parada {
    parar(
        "Outro arquivo tomou o lugar do original. Salvar por cima apagaria esse outro arquivo.",
        true,
    )
}

/// Exatamente `n` bytes, sem passar por nenhum cache.
fn ler(fonte: &dyn ByteSource, de: u64, n: u64) -> io::Result<Vec<u8>> {
    let mut buf = vec![0; n as usize];
    let mut lidos = 0;
    while lidos < buf.len() {
        match fonte.read_at(de + lidos as u64, &mut buf[lidos..])? {
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "O arquivo original ficou menor durante a leitura.",
                ));
            }
            k => lidos += k,
        }
    }
    Ok(buf)
}

fn salvar(p: &Pedido, onde: Onde, comum: &Comum) -> Result<Salvo, Parada> {
    match onde {
        Onde::NoOriginal(aceito) => no_original(p, aceito, comum),
        Onde::Outro(destino) => em_outro(p, destino, comum),
    }
}

fn continuar(comum: &Comum) -> Result<(), Parada> {
    if comum.parar.load(Ordering::Relaxed) {
        return Err(Parada::Sem(Salvamento::Cancelado.into()));
    }
    Ok(())
}

fn em_outro(p: &Pedido, destino: Destino, comum: &Comum) -> Result<Salvo, Parada> {
    p.original.conferir(&*p.original.fonte)?;
    (p.em)(Passo::Conferido)?;
    // Não há como dizer quanto falta: `criar` só confere a folga.
    let mut g = Gravacao::criar(destino, sem_mudar(&p.livre, p.texto.tamanho()))?;
    (p.em)(Passo::Criado)?;
    copiar(p, &mut g, comum)?;
    // O que foi lido no meio de uma reescrita não vale.
    p.original.conferir(&*p.original.fonte)?;
    let bytes = g.bytes();
    let pronta = g.fechar()?;
    (p.em)(Passo::Fechado)?;
    continuar(comum)?;
    comum.trocando.store(true, Ordering::Relaxed);
    let identidade = Identidade::do_caminho(pronta.parcial()).ok();
    let caminho = pronta.concluir().map_err(|n| parar(n.motivo, true))?;
    Ok(Salvo {
        caminho,
        identidade,
        bytes,
        acrescentados: 0,
        perdidos: 0,
        sobra: None,
    })
}

/// Na rede, um servidor pode não avisar do que ele mesmo grava, nem respeitar as nossas travas. Só
/// com o arquivo fechado por um tempo dá para saber o tamanho dele. `true` se foi preciso esperar.
fn esperar_o_servidor(p: &Pedido, comum: &Comum) -> Result<bool, Parada> {
    let Some(solto) = p.solto.as_deref().filter(|s| !s.confiavel()) else {
        return Ok(false);
    };
    comum.conferindo.store(true, Ordering::Relaxed);
    let esfriou = solto.esfriar(|| !comum.parar.load(Ordering::Relaxed));
    comum.conferindo.store(false, Ordering::Relaxed);
    continuar(comum)?;
    if !esfriou {
        return Err(parar(
            "Não deu para confirmar o tamanho deste arquivo na rede, e linhas novas poderiam se \
             perder.",
            true,
        ));
    }
    Ok(true)
}

fn no_original(p: &Pedido, aceito: Aceito, comum: &Comum) -> Result<Salvo, Parada> {
    let o = &*p.original;
    // Salvar no lugar de um atalho do sistema de arquivos trocaria o atalho, e não o arquivo.
    let atalho = std::fs::symlink_metadata(&o.caminho).is_ok_and(|m| m.file_type().is_symlink());
    let caminho = if atalho {
        std::fs::canonicalize(&o.caminho)?
    } else {
        std::path::absolute(&o.caminho)?
    };
    let (visto, como_era) = {
        let trava = o.travar(&caminho)?;
        let como_era = trava.arquivo().metadata()?;
        recusar_especiais(trava.arquivo(), &como_era)?;
        let visto = o.conferir(&trava)?;
        (visto, como_era)
    };
    // Só para saber se é permitido: nada é gravado por aqui.
    let gravar = OpenOptions::new().write(true).open(&caminho);
    drop(gravar.map_err(|e| o.nao_abriu(e))?);
    if let Some(d) = o.duvida(visto, aceito) {
        return Err(Parada::Sem(Salvamento::Confirmar(d).into()));
    }
    let precisa = p.texto.tamanho() + (visto.len - o.len);
    if (p.livre)(caminho.parent().unwrap_or(&caminho))
        .is_ok_and(|n| n < precisa.saturating_add(FOLGA_NO_DISCO))
    {
        return Err(io::Error::from(io::ErrorKind::StorageFull).into());
    }
    (p.em)(Passo::Conferido)?;

    let mut g = Gravacao::criar(
        Destino::do_original(caminho.clone()),
        sem_mudar(&p.livre, 0),
    )?;
    // Antes do texto: quem não pode ler o original também não pode ler o parcial.
    copiar_permissoes(&caminho, g.parcial())?;
    (p.em)(Passo::Criado)?;
    copiar(p, &mut g, comum)?;
    g.sincronizar()?;
    (p.em)(Passo::Copiado)?;
    continuar(comum)?;
    let esperou = esperar_o_servidor(p, comum)?;

    // Daqui até a troca, ninguém mais grava no original.
    comum.trocando.store(true, Ordering::Relaxed);
    let trava = o.travar(&caminho)?;
    (p.em)(Passo::Travado)?;
    let agora = o.conferir(&trava)?;
    if agora.len < visto.len || (agora.len == visto.len && agora != visto) {
        return Err(parar(
            "Outro programa alterou o arquivo durante o salvamento. Nada foi salvo.",
            true,
        ));
    }
    if esperou && agora.len > visto.len {
        return Err(parar(
            "Este arquivo da rede ainda está recebendo linhas, e as que chegassem durante a troca \
             poderiam se perder.",
            true,
        ));
    }
    if esperou && let Some(s) = &p.solto {
        // Quem ainda lê o original precisa dele aberto antes de o nome levar ao novo.
        s.reabrir()?;
    }
    let acrescentados = agora.len - o.len;
    if acrescentados > 0 {
        separar_do_fim(p, &mut g)?;
        let mut pos = o.len;
        while pos < agora.len {
            let n = (agora.len - pos).min(BLOCO as u64);
            g.gravar(&ler(&trava, pos, n)?)?;
            pos += n;
        }
    }
    (p.em)(Passo::Acrescentado)?;
    let bytes = g.bytes();
    let pronta = g.fechar()?;
    if std::fs::metadata(pronta.parcial())?.len() != bytes {
        return Err(parar("O disco não gravou o texto inteiro.", true));
    }
    copiar_atributos(&como_era, pronta.parcial())?;
    let identidade = Identidade::do_caminho(pronta.parcial()).ok();
    (p.em)(Passo::Fechado)?;
    // O Windows não deixa trocar um arquivo travado, nem por nós.
    drop(trava);
    if !Identidade::do_caminho(&caminho).is_ok_and(|h| h == o.identidade.1) {
        return Err(substituido());
    }
    let sobra = trocar(p, pronta.parcial(), &caminho)?;
    pronta.entregar();
    let (tardios, perdidos) = guardar_tardios(&*o.fonte, agora.len, &caminho);
    // O arquivo já é o novo: nada do que vier depois é uma falha ao salvar.
    let _ = (p.em)(Passo::Trocado);
    Ok(Salvo {
        caminho: o.caminho.clone(),
        identidade,
        bytes: bytes + tardios,
        acrescentados: acrescentados + tardios,
        perdidos,
        sobra,
    })
}

/// O espaço livre, descontado o que ainda vai ser gravado, só na primeira consulta.
fn sem_mudar(livre: &EspacoLivre, falta: u64) -> EspacoLivre {
    let livre = livre.clone();
    let falta = AtomicU64::new(falta);
    Arc::new(move |pasta: &Path| {
        let falta = falta.swap(0, Ordering::Relaxed);
        livre(pasta).map(|n| n.saturating_sub(falta))
    })
}

/// Arquivos em que a troca mudaria mais que o texto.
fn recusar_especiais(arquivo: &File, dados: &Metadata) -> Result<(), Parada> {
    let atributos = dados.file_attributes();
    if atributos & FILE_ATTRIBUTE_READONLY != 0 {
        return Err(parar("Este arquivo é somente leitura.", true));
    }
    if atributos & FILE_ATTRIBUTE_ENCRYPTED != 0 {
        return Err(parar(
            "Este arquivo é criptografado pelo Windows, e a cópia nova não seria.",
            true,
        ));
    }
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: o arquivo está aberto, e `info` tem o tamanho que a função espera. Zeros são um
    // valor válido para a estrutura, mesmo que a chamada falhe.
    let info = unsafe {
        GetFileInformationByHandle(arquivo.as_raw_handle(), info.as_mut_ptr());
        info.assume_init()
    };
    if info.nNumberOfLinks > 1 {
        return Err(parar(
            "Este arquivo tem mais de um nome no disco, e os outros ficariam com o texto antigo.",
            true,
        ));
    }
    Ok(())
}

fn copiar(p: &Pedido, g: &mut Gravacao, comum: &Comum) -> Result<(), Parada> {
    let total = p.texto.tamanho();
    let mut feito = 0;
    let mut no_meio = false;
    for (_, peca) in p.texto.pecas() {
        let mut parou = None;
        let r = p.texto.visitar_peca(peca, |bytes| {
            if let Err(e) = continuar(comum) {
                parou = Some(e);
                return Err(io::ErrorKind::Interrupted.into());
            }
            g.gravar(bytes)?;
            feito += bytes.len() as u64;
            let milesimos = (feito as f64 / total as f64 * 990.0) as u64;
            comum.feito.store(milesimos, Ordering::Relaxed);
            if !no_meio && feito * 2 >= total {
                no_meio = true;
                (p.em)(Passo::NoMeio)?;
            }
            Ok(())
        });
        if let Some(parada) = parou {
            return Err(parada);
        }
        r?;
    }
    if feito != total {
        return Err(parar("O texto não foi lido por inteiro.", true));
    }
    Ok(())
}

/// Se o original acabava em uma linha completa e o texto editado não, a primeira linha nova
/// ficaria grudada na última.
fn separar_do_fim(p: &Pedido, g: &mut Gravacao) -> Result<(), Parada> {
    let texto = &p.texto;
    let acaba_em_quebra = |bytes: &[u8], fim: u64| {
        let base = fim - bytes.len() as u64;
        newline_ends(bytes, base, p.enc).any(|q| q == fim)
    };
    let n = 2.min(p.original.fim.len());
    let do_original = &p.original.fim[p.original.fim.len() - n..];
    let fim = texto.tamanho();
    let do_texto = texto.ler(fim.saturating_sub(2), 2)?;
    let vazio = fim <= 3
        && p.enc
            .decodificar(&texto.ler(0, 3)?)
            .trim_matches('\u{feff}')
            .is_empty();
    if !vazio && acaba_em_quebra(do_original, p.original.len) && !acaba_em_quebra(&do_texto, fim) {
        let final_do_original = p.enc.decodificar(&p.original.fim).into_owned();
        let quebra = if final_do_original.ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        g.gravar(&p.enc.codificar(quebra).unwrap_or_default())?;
    }
    Ok(())
}

/// Dá ao parcial o nome do original. Devolve onde o original ficou, se não pôde ser apagado.
fn trocar(p: &Pedido, parcial: &Path, original: &Path) -> Result<Option<PathBuf>, Parada> {
    let unica = (p.em)(Passo::TrocaUnica).and_then(|()| std::fs::rename(parcial, original));
    let Err(e) = unica else {
        return Ok(None);
    };
    // Em alguns discos, como os da rede, não dá para substituir um arquivo aberto. Mas dá para
    // mudar o nome dele.
    let mut nome = original.file_name().unwrap_or_default().to_owned();
    nome.push(format!(".rustnotes-original-{}", nome_sorteado()));
    let guardado = original.with_file_name(nome);
    if renomear(original, &guardado, false).is_err() {
        return Err(
            if em_uso(&e) || e.kind() == io::ErrorKind::PermissionDenied {
                parar(
                    "O Windows não deixou substituir o arquivo. Outro programa pode estar usando.",
                    true,
                )
            } else {
                e.into()
            },
        );
    }
    let r = (p.em)(Passo::OriginalRenomeado).and_then(|()| renomear(parcial, original, false));
    if let Err(e) = r {
        return Err(match renomear(&guardado, original, false) {
            Ok(()) => e.into(),
            Err(_) => parar(
                format!(
                    "Não deu para salvar ({e}), nem para devolver o nome do original. Ele está \
                     inteiro em {}",
                    guardado.display()
                ),
                true,
            ),
        });
    }
    Ok(std::fs::remove_file(&guardado).is_err().then_some(guardado))
}

/// Entre soltar a trava e trocar os arquivos, outro programa pode ter escrito no original, que ainda
/// está aberto aqui. Devolve quantos bytes foram para o arquivo novo e quantos não.
fn guardar_tardios(original: &dyn ByteSource, ate: u64, novo: &Path) -> (u64, u64) {
    let len = original.len().unwrap_or(ate).max(ate);
    let mut pos = ate;
    let mut guardar = || -> io::Result<()> {
        let mut arquivo = OpenOptions::new().append(true).open(novo)?;
        while pos < len {
            let n = (len - pos).min(BLOCO as u64);
            arquivo.write_all(&ler(original, pos, n)?)?;
            pos += n;
        }
        arquivo.sync_all()
    };
    if len > ate {
        // Um antivírus pode estar olhando o arquivo novo.
        for _ in 0..10 {
            match guardar() {
                Err(e) if em_uso(&e) => std::thread::sleep(Duration::from_millis(50)),
                _ => break,
            }
        }
    }
    (pos - ate, len - pos)
}

/// Quem pode ler e alterar o arquivo.
fn copiar_permissoes(de: &Path, para: &Path) -> Result<(), Parada> {
    // Discos sem permissões não têm o que copiar.
    let (Some(mut original), atual) = (permissoes(de), permissoes(para)) else {
        return Ok(());
    };
    if atual.as_ref() == Some(&original) {
        return Ok(());
    }
    // O controle ocupa os bytes 2 e 3. O Windows só guarda que a herança é automática se alguém
    // pedir.
    if original[0] & (u64::from(SE_DACL_AUTO_INHERITED) << 16) != 0 {
        original[0] |= u64::from(SE_DACL_AUTO_INHERIT_REQ) << 16;
    }
    let caminho = para_o_windows(para);
    // SAFETY: o caminho termina em zero, e o descritor veio inteiro do Windows, em memória
    // alinhada. Os dois continuam vivos durante a chamada.
    let ok = unsafe {
        SetFileSecurityW(
            caminho.as_ptr(),
            DACL_SECURITY_INFORMATION,
            original.as_ptr().cast_mut().cast(),
        )
    };
    if ok == 0 {
        return Err(parar(
            "Não deu para manter as permissões do arquivo original.",
            true,
        ));
    }
    Ok(())
}

/// O descritor de segurança, em memória alinhada.
fn permissoes(caminho: &Path) -> Option<Vec<u64>> {
    let caminho = para_o_windows(caminho);
    let mut precisa = 0;
    // SAFETY: com tamanho zero, nada é gravado além de `precisa`.
    unsafe {
        GetFileSecurityW(
            caminho.as_ptr(),
            DACL_SECURITY_INFORMATION,
            null_mut(),
            0,
            &mut precisa,
        )
    };
    let mut descritor = vec![0u64; (precisa as usize).div_ceil(8)];
    // SAFETY: `descritor` tem ao menos `precisa` bytes.
    let ok = unsafe {
        GetFileSecurityW(
            caminho.as_ptr(),
            DACL_SECURITY_INFORMATION,
            descritor.as_mut_ptr().cast(),
            precisa,
            &mut precisa,
        )
    };
    (ok != 0 && precisa > 0).then_some(descritor)
}

/// A data de criação e o que aparece nas propriedades do arquivo.
fn copiar_atributos(como_era: &Metadata, parcial: &Path) -> io::Result<()> {
    if let Ok(criado) = como_era.created() {
        let arquivo = OpenOptions::new().write(true).open(parcial)?;
        // É só uma data: alguns discos não a guardam.
        let _ = arquivo.set_times(FileTimes::new().set_created(criado));
    }
    let manter = FILE_ATTRIBUTE_ARCHIVE
        | FILE_ATTRIBUTE_HIDDEN
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED
        | FILE_ATTRIBUTE_SYSTEM;
    let atributos = como_era.file_attributes() & manter;
    if atributos != 0 {
        let caminho = para_o_windows(parcial);
        // SAFETY: o caminho termina em zero e continua vivo durante a chamada.
        if unsafe { SetFileAttributesW(caminho.as_ptr(), atributos) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod testes;
