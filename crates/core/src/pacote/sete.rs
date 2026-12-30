//! Lista e descompactação do `.7z`. Só este arquivo conhece a biblioteca que faz isso.

use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use sevenz_rust2::{Archive, ArchiveEntry, Block, BlockDecoder, EncoderMethod, Error, Password};

use super::fluxo::{danificado, incompleto};
use super::{Entrada, Impedimento, MAXIMO_DE_ENTRADAS, nome_para_mostrar};
use crate::source::ByteSource;

/// Assinatura, versão e onde está a lista.
const CABECALHO: usize = 32;
/// Memória para ler a lista. Um pacote malicioso não consegue pedir mais.
const MEMORIA_DA_LISTA: usize = 64 << 20;
/// O que os métodos usam além do dicionário.
const MEMORIA_FIXA: u64 = 1 << 20;
const MEMORIA_DO_BZIP2: u64 = 4 << 20;
/// A biblioteca soma as tabelas à memória do dicionário.
const FOLGA_DAS_TABELAS: u64 = 8 << 20;
const JANELA: usize = 256 << 10;
/// O filtro BCJ2 lê de quatro lugares ao mesmo tempo.
const JANELAS: usize = 4;
const TRECHO: usize = 256 << 10;

/// A lista de um pacote, sem os nomes.
pub(super) struct Sete(Archive);

/// O que é preciso para extrair um arquivo.
pub(super) struct Exigido {
    pub memoria: u64,
    pub tamanho: u64,
    /// Bytes de outros arquivos que saem antes deste no mesmo bloco.
    pub anteriores: u64,
}

/// O que sai da descompactação.
pub(super) enum Parte<'a> {
    /// Tantos bytes de um arquivo que vem antes e não interessa.
    Anterior(u64),
    Texto(&'a [u8]),
}

type Receber<'a> = &'a mut dyn FnMut(Parte<'_>) -> io::Result<()>;

/// `algo.7z.002` não tem nada que o identifique por dentro.
pub(super) fn e_uma_parte(caminho: &Path) -> bool {
    let nome = caminho.file_name().unwrap_or_default().to_string_lossy();
    let numero = |e: &str| e.len() >= 3 && e.bytes().all(|b| b.is_ascii_digit());
    nome.rsplit_once('.')
        .is_some_and(|(antes, extensao)| numero(extensao) && antes.to_lowercase().ends_with(".7z"))
}

pub(super) fn dividido() -> io::Error {
    io::Error::other(
        "é uma parte de um pacote dividido em vários arquivos; junte as partes com o 7-Zip",
    )
}

/// A lista fica no fim, e um pacote cortado não a tem.
fn conferir_o_fim(fonte: &dyn ByteSource, caminho: &Path) -> io::Result<()> {
    let mut c = [0; CABECALHO];
    let mut lidos = 0;
    while lidos < c.len() {
        match fonte.read_at(lidos as u64, &mut c[lidos..])? {
            0 => break,
            n => lidos += n,
        }
    }
    let numero = |i: usize| {
        c[i..i + 8]
            .iter()
            .rev()
            .fold(0, |n, b| n << 8 | u64::from(*b))
    };
    let fim = numero(12).checked_add(numero(20));
    let fim = fim.and_then(|f| f.checked_add(CABECALHO as u64));
    // Tudo zerado: quem criava o pacote parou antes de terminar.
    let inacabado = c[8..].iter().all(|b| *b == 0);
    let len = fonte.len()?;
    if lidos == c.len() && !inacabado && fim.is_some_and(|f| f <= len) {
        return Ok(());
    }
    if e_uma_parte(caminho) {
        return Err(dividido());
    }
    Err(io::Error::other(
        "o pacote está incompleto: a lista de arquivos fica no final, que não chegou",
    ))
}

pub(super) fn listar(
    fonte: &Arc<dyn ByteSource>,
    caminho: &Path,
) -> io::Result<(Vec<Entrada>, Sete)> {
    conferir_o_fim(&**fonte, caminho)?;
    let mut leitor = Leitor::novo(fonte.clone())?;
    let lido = sem_panico(|| {
        let limite = MEMORIA_DA_LISTA >> 10;
        Archive::read_with_memory_limit(&mut leitor, &Password::empty(), limite)
    });
    if let Some(e) = leitor.falha {
        return Err(e);
    }
    let mut a = lido?.map_err(|e| {
        io::Error::other(match e {
            Error::UnsupportedCompressionMethod(m) if m.contains("AES") => {
                "o pacote é protegido por senha, até a lista de arquivos"
            }
            Error::PasswordRequired => "o pacote é protegido por senha, até a lista de arquivos",
            Error::MaxMemLimited { .. } => "a lista de arquivos do pacote é grande demais",
            Error::UnsupportedCompressionMethod(_) => {
                "a lista de arquivos do pacote usa uma compressão não suportada"
            }
            _ => "a lista de arquivos do pacote está danificada",
        })
    })?;
    let quantas = a.files.len();
    if quantas > MAXIMO_DE_ENTRADAS {
        return Err(io::Error::other(format!(
            "o pacote tem arquivos demais: {quantas}. O limite é {MAXIMO_DE_ENTRADAS}"
        )));
    }
    let mut entradas = Vec::with_capacity(quantas);
    for i in 0..quantas {
        let impedimento = impedimento(&a, i);
        let f = &mut a.files[i];
        entradas.push(Entrada {
            nome: nome_para_mostrar(&std::mem::take(&mut f.name)),
            tamanho: (!f.is_directory).then_some(if f.has_stream { f.size } else { 0 }),
            impedimento,
        });
    }
    Ok((entradas, Sete(a)))
}

fn impedimento(a: &Archive, i: usize) -> Option<Impedimento> {
    let f = &a.files[i];
    if f.is_directory {
        return Some(Impedimento::Pasta);
    }
    if f.is_anti_item {
        return Some(Impedimento::Especial);
    }
    if e_atalho(f) {
        return Some(Impedimento::Atalho);
    }
    let bloco = a.stream_map.file_block_index.get(i).copied().flatten();
    let metodos = &bloco.and_then(|b| a.blocks.get(b))?.coders;
    let metodos = || metodos.iter().map(|c| c.encoder_method_id());
    if metodos().any(|m| m == EncoderMethod::ID_AES256_SHA256) {
        return Some(Impedimento::Senha);
    }
    (!metodos().all(suportado)).then_some(Impedimento::Compressao)
}

fn e_atalho(f: &ArchiveEntry) -> bool {
    const PONTO_DE_NOVA_ANALISE: u32 = 0x400;
    // No Linux, o tipo do arquivo vai nos 16 bits de cima.
    const DO_LINUX: u32 = 0x8000;
    let a = f.windows_attributes;
    f.has_windows_attributes
        && (a & PONTO_DE_NOVA_ANALISE != 0 || a & DO_LINUX != 0 && a >> 28 == 0xA)
}

fn suportado(metodo: &[u8]) -> bool {
    [
        EncoderMethod::ID_COPY,
        EncoderMethod::ID_LZMA,
        EncoderMethod::ID_LZMA2,
        EncoderMethod::ID_PPMD,
        EncoderMethod::ID_BZIP2,
        EncoderMethod::ID_DELTA,
        EncoderMethod::ID_BCJ_X86,
        EncoderMethod::ID_BCJ2,
        EncoderMethod::ID_BCJ_PPC,
        EncoderMethod::ID_BCJ_IA64,
        EncoderMethod::ID_BCJ_ARM,
        EncoderMethod::ID_BCJ_ARM64,
        EncoderMethod::ID_BCJ_ARM_THUMB,
        EncoderMethod::ID_BCJ_SPARC,
        EncoderMethod::ID_BCJ_RISCV,
    ]
    .contains(&metodo)
}

/// Quanto o bloco inteiro ocupa ao ser descompactado.
fn memoria(b: &Block) -> u64 {
    let numero = |p: &[u8]| p.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b));
    let de_um = |(i, c): (usize, &sevenz_rust2::Coder)| {
        let p = c.properties();
        // O dicionário nunca passa do tamanho do que sai.
        let usado = |dicionario: u64| dicionario.min(b.get_unpack_size_at_index(i));
        match c.encoder_method_id() {
            EncoderMethod::ID_LZMA => usado(numero(p.get(1..5).unwrap_or_default())),
            EncoderMethod::ID_LZMA2 => {
                let n = u32::from(p.first().copied().unwrap_or(0)).min(40);
                usado((2 | u64::from(n & 1)) << (n / 2 + 11))
            }
            EncoderMethod::ID_PPMD => numero(p.get(1..5).unwrap_or_default()),
            EncoderMethod::ID_BZIP2 => MEMORIA_DO_BZIP2,
            _ => 0,
        }
    };
    MEMORIA_FIXA + b.coders.iter().enumerate().map(de_um).sum::<u64>()
}

impl Sete {
    fn bloco(&self, i: usize) -> Option<(usize, usize)> {
        let m = &self.0.stream_map;
        let b = m.file_block_index.get(i).copied().flatten()?;
        Some((b, *m.block_first_file_index.get(b)?))
    }

    /// `None` se o arquivo está vazio.
    pub fn exigido(&self, i: usize) -> Option<Exigido> {
        let (b, primeiro) = self.bloco(i)?;
        let anteriores = self.0.files.get(primeiro..i)?;
        let anteriores = anteriores.iter().filter(|f| f.has_stream).map(|f| f.size);
        Some(Exigido {
            memoria: memoria(self.0.blocks.get(b)?),
            tamanho: self.0.files[i].size,
            anteriores: anteriores.fold(0, u64::saturating_add),
        })
    }

    /// Entrega o texto do arquivo `i` em ordem. `memoria` é o limite aceito.
    ///
    /// Um erro do pacote é `UnexpectedEof` ou `InvalidData`. Um erro de `receber` volta igual.
    pub fn extrair(
        &self,
        i: usize,
        fonte: Arc<dyn ByteSource>,
        memoria: u64,
        receber: Receber<'_>,
    ) -> io::Result<()> {
        let (bloco, primeiro) = self.bloco(i).ok_or_else(danificado)?;
        let limite = usize::try_from((memoria + FOLGA_DAS_TABELAS) >> 10).unwrap_or(usize::MAX);
        let mut leitor = Leitor::novo(fonte)?;
        let mut falha = None;
        let mut n = primeiro;
        let mut achou = false;
        let mut buf = vec![0; TRECHO];
        let senha = Password::empty();
        let r = sem_panico(|| {
            let d =
                BlockDecoder::new_with_memory_limit(1, limite, bloco, &self.0, &senha, &mut leitor);
            d.for_each_entries(&mut |f, saida| {
                let este = n == i;
                n += 1;
                match copiar(f.size, saida, este, &mut buf, receber) {
                    Ok(()) => {
                        achou |= este;
                        Ok(!este)
                    }
                    Err(Falha::DeQuemRecebe(e)) => {
                        falha = Some(e);
                        Err(Error::Other("".into()))
                    }
                    Err(Falha::DoPacote(e)) => Err(e.into()),
                }
            })
        });
        if let Some(e) = falha.or(leitor.falha) {
            return Err(e);
        }
        match r? {
            Ok(_) if achou => Ok(()),
            Ok(_) => Err(danificado()),
            Err(e) => Err(traduzir(&e)),
        }
    }
}

/// Um pacote feito de propósito poderia achar um defeito na biblioteca.
fn sem_panico<T>(f: impl FnOnce() -> T) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| danificado())
}

fn traduzir(e: &Error) -> io::Error {
    match e {
        Error::Io(e, _) if soma_errada(e) => nao_confere(),
        Error::Io(e, _) if e.kind() == io::ErrorKind::UnexpectedEof => incompleto(),
        Error::ChecksumVerificationFailed => nao_confere(),
        _ => danificado(),
    }
}

fn nao_confere() -> io::Error {
    let texto = "o conteúdo não confere com o que o pacote declara";
    io::Error::new(io::ErrorKind::InvalidData, texto)
}

fn soma_errada(e: &io::Error) -> bool {
    let e = e.get_ref().and_then(|e| e.downcast_ref::<Error>());
    matches!(e, Some(Error::ChecksumVerificationFailed))
}

enum Falha {
    DoPacote(io::Error),
    DeQuemRecebe(io::Error),
}

/// Lê um arquivo do bloco até o fim. Só o que interessa é entregue como texto.
fn copiar(
    tamanho: u64,
    saida: &mut dyn Read,
    este: bool,
    buf: &mut [u8],
    receber: Receber<'_>,
) -> Result<(), Falha> {
    let mut entregar = |t: &[u8]| {
        receber(if este {
            Parte::Texto(t)
        } else {
            Parte::Anterior(t.len() as u64)
        })
        .map_err(Falha::DeQuemRecebe)
    };
    let mut falta = tamanho;
    loop {
        // O último byte vai separado: se a soma não confere, a biblioteca não diz quantos leu.
        let n = match falta {
            0 | 1 => 1,
            _ => usize::try_from(falta - 1)
                .unwrap_or(usize::MAX)
                .min(buf.len()),
        };
        match saida.read(&mut buf[..n]) {
            Ok(0) if falta == 0 => return Ok(()),
            Ok(0) => return Err(Falha::DoPacote(io::ErrorKind::UnexpectedEof.into())),
            Ok(k) => {
                falta = falta.saturating_sub(k as u64);
                entregar(&buf[..k])?;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                if falta == 1 && soma_errada(&e) {
                    entregar(&buf[..1])?;
                }
                return Err(Falha::DoPacote(e));
            }
        }
    }
}

/// O arquivo do pacote como a biblioteca espera, lido em trechos grandes.
struct Leitor {
    fonte: Arc<dyn ByteSource>,
    len: u64,
    pos: u64,
    /// As mais recentes primeiro.
    janelas: Vec<(u64, Vec<u8>)>,
    /// A biblioteca não devolve o erro original.
    falha: Option<io::Error>,
}

impl Leitor {
    fn novo(fonte: Arc<dyn ByteSource>) -> io::Result<Self> {
        Ok(Self {
            len: fonte.len()?,
            fonte,
            pos: 0,
            janelas: Vec::new(),
            falha: None,
        })
    }

    fn janela(&mut self) -> io::Result<&(u64, Vec<u8>)> {
        let pos = self.pos;
        let tem = |(de, b): &(u64, Vec<u8>)| (*de..de + b.len() as u64).contains(&pos);
        if let Some(i) = self.janelas.iter().position(tem) {
            self.janelas[..=i].rotate_right(1);
            return Ok(&self.janelas[0]);
        }
        let mut b = match self.janelas.len() {
            JANELAS => self.janelas.pop().unwrap_or_default().1,
            _ => Vec::new(),
        };
        b.resize(JANELA, 0);
        let n = self.fonte.read_at(pos, &mut b)?;
        b.truncate(n);
        self.janelas.insert(0, (pos, b));
        Ok(&self.janelas[0])
    }
}

impl Read for Leitor {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pos = self.pos;
        let (de, b) = match self.janela() {
            Ok(j) => j,
            Err(e) => {
                self.falha.get_or_insert(e);
                return Err(io::Error::other("a leitura do pacote falhou"));
            }
        };
        let resto = b.get((pos - de) as usize..).unwrap_or_default();
        let n = resto.len().min(buf.len());
        buf[..n].copy_from_slice(&resto[..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Leitor {
    fn seek(&mut self, para: SeekFrom) -> io::Result<u64> {
        let nova = match para {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = nova.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
