//! Lê um trecho escolhido na tela, para copiar, em outra thread e com tamanho limitado.

use std::io;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::area::Texto;
use crate::cache::BlockCache;
use crate::contagem::{Contagem, numero_em, posicoes, travar};
use crate::criterio::Filtragem;
use crate::encoding::{TextEncoding, bytes_de_caracteres, newline_ends};
use crate::fio::{self, Fio};
use crate::source::ByteSource;
use crate::varredura::Varredura;

/// Quanto texto, em UTF-8, uma cópia pode ter.
pub const LIMITE: usize = 8 << 20;
/// Par, para não cortar uma unidade de UTF-16.
const BLOCO: usize = 256 << 10;
const BLOCOS_GUARDADOS: usize = 3;
/// Mais que os bytes de uma linha visual.
const LINHA_VISUAL: usize = 40 << 10;
const FILTRADAS_POR_VEZ: usize = 4096;
/// Acima disto, a cópia pega emprestada parte da memória do cache da tela.
const COPIA_GRANDE: usize = 1 << 20;
/// Mais que uma tela de linhas comuns.
const CACHE_DURANTE_A_COPIA: usize = 4 << 20;

/// Um lugar entre dois caracteres da tela.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ponto {
    /// Início da linha visual, em bytes.
    pub linha: u64,
    /// Quantos caracteres da linha vêm antes.
    pub caractere: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Faixa {
    pub de: Ponto,
    pub ate: Ponto,
    /// Vai do começo da linha de `de` ao fim da linha de `ate`, com a quebra.
    pub linhas_inteiras: bool,
}

#[derive(Debug)]
pub enum Copiado {
    Texto {
        texto: Texto,
        /// Em UTF-8, como o limite.
        bytes: usize,
        /// Caracteres NUL que viraram espaços: na área de transferência, eles encerram o texto.
        nulos: u64,
    },
    /// Passa do limite, e por isso nada foi copiado.
    Grande,
    /// O filtro ainda não examinou todo o trecho.
    FiltroIncompleto,
    Cancelado,
    Erro(String),
}

/// O filtro em uso quando a cópia foi pedida.
pub(crate) struct Filtro {
    pub filtragem: Filtragem,
    pub contagem: Arc<Mutex<Contagem>>,
}

pub(crate) struct Pedido {
    pub fonte: Arc<dyn ByteSource>,
    /// O que a tela já leu não precisa ser lido, nem baixado, de novo.
    pub da_tela: Arc<BlockCache>,
    pub enc: TextEncoding,
    /// Do fim do BOM ao fim do que já é conhecido.
    pub conteudo: Range<u64>,
    pub filtro: Option<Filtro>,
    pub faixa: Faixa,
    pub limite: usize,
}

struct ComATela {
    fonte: Arc<dyn ByteSource>,
    da_tela: Arc<BlockCache>,
}

impl ByteSource for ComATela {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        match self.da_tela.espiar(offset, buf) {
            Some(n) => Ok(n),
            None => self.fonte.read_at(offset, buf),
        }
    }
}

#[derive(Default)]
struct Comum {
    parar: AtomicBool,
    /// Em milésimos.
    feito: AtomicU64,
    resultado: Mutex<Option<Copiado>>,
}

/// Uma cópia em andamento; ao ser descartada, cancela e aguarda.
pub(crate) struct Copia {
    comum: Arc<Comum>,
    thread: Option<Fio>,
}

impl Copia {
    pub fn iniciar(pedido: Pedido) -> Self {
        let comum = Arc::new(Comum::default());
        let c = comum.clone();
        let thread = Some(fio::iniciar(move || {
            // Sem um resultado, a tela esperaria para sempre.
            let r = catch_unwind(AssertUnwindSafe(|| copiar(&pedido, &c)));
            let r = r.unwrap_or_else(|_| Copiado::Erro("erro interno".into()));
            *travar(&c.resultado) = Some(r);
        }));
        Self { comum, thread }
    }

    pub fn progresso(&self) -> f32 {
        self.comum.feito.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Não espera. O resultado passa a ser `Cancelado`, se ainda não estiver pronto.
    pub fn cancelar(&self) {
        self.comum.parar.store(true, Ordering::Relaxed);
    }

    /// Entrega o resultado uma única vez.
    pub fn resultado(&self) -> Option<Copiado> {
        travar(&self.comum.resultado).take()
    }
}

impl Drop for Copia {
    fn drop(&mut self) {
        self.cancelar();
        if let Some(t) = self.thread.take() {
            t.esperar();
        }
    }
}

/// Por que uma cópia termina antes da hora.
enum Parada {
    Erro(io::Error),
    Sem(Copiado),
}

impl From<io::Error> for Parada {
    fn from(e: io::Error) -> Self {
        Self::Erro(e)
    }
}

fn copiar(pedido: &Pedido, comum: &Comum) -> Copiado {
    let com_a_tela = ComATela {
        fonte: pedido.fonte.clone(),
        da_tela: pedido.da_tela.clone(),
    };
    let mut leitor = Leitor {
        fonte: BlockCache::new(Arc::new(com_a_tela), BLOCO, BLOCOS_GUARDADOS * BLOCO),
        pedido,
        comum,
        bytes_do_texto: 0,
        nulos: 0,
        trecho: 0..0,
    };
    match leitor.ler() {
        Ok(texto) => Copiado::Texto {
            texto,
            bytes: leitor.bytes_do_texto,
            nulos: leitor.nulos,
        },
        Err(Parada::Sem(motivo)) => motivo,
        Err(Parada::Erro(e)) => Copiado::Erro(e.to_string()),
    }
}

struct Leitor<'a> {
    fonte: BlockCache,
    pedido: &'a Pedido,
    comum: &'a Comum,
    /// Em UTF-8, que é a medida do limite.
    bytes_do_texto: usize,
    nulos: u64,
    /// O que está sendo copiado, em bytes.
    trecho: Range<u64>,
}

impl Leitor<'_> {
    fn ler(&mut self) -> Result<Texto, Parada> {
        let Faixa {
            de,
            ate,
            linhas_inteiras,
        } = self.pedido.faixa;
        let conteudo = &self.pedido.conteudo;
        self.trecho = if linhas_inteiras {
            let grande = || Parada::Sem(Copiado::Grande);
            let limite = self.pedido.limite as u64 * self.menor_expansao();
            let inicio = self.inicio_da_linha(de.linha, limite)?;
            let fim = self.fim_da_linha(ate.linha, conteudo.end, limite)?;
            inicio.ok_or_else(grande)?..fim.ok_or_else(grande)?
        } else {
            self.posicao(de)?..self.posicao(ate)?
        };
        self.trecho.end = self.trecho.end.clamp(conteudo.start, conteudo.end);
        self.trecho.start = self.trecho.start.clamp(conteudo.start, self.trecho.end);
        // Sem filtro, dá para saber sem ler nada: cada caractere ocupa ao menos isto.
        let bytes = self.trecho.end - self.trecho.start;
        let sem_filtro = self.pedido.filtro.is_none();
        if sem_filtro && bytes / self.menor_expansao() > self.pedido.limite as u64 {
            return Err(Parada::Sem(Copiado::Grande));
        }
        let mut texto = self.reservar()?;
        match &self.pedido.filtro {
            Some(f) => self.filtradas(f, &mut texto)?,
            None => self.juntar(self.trecho.clone(), &mut texto)?,
        }
        texto.terminar()?;
        Ok(texto)
    }

    /// Bytes do arquivo que cabem, no máximo, em um byte do texto copiado.
    fn menor_expansao(&self) -> u64 {
        if self.pedido.enc.is_utf16() { 2 } else { 1 }
    }

    fn continuar(&self, pos: u64) -> Result<(), Parada> {
        if self.comum.parar.load(Ordering::Relaxed) {
            return Err(Parada::Sem(Copiado::Cancelado));
        }
        let total = (self.trecho.end - self.trecho.start).max(1);
        let feito = pos.clamp(self.trecho.start, self.trecho.end) - self.trecho.start;
        let milesimos = (feito as f64 / total as f64 * 1000.0) as u64;
        self.comum.feito.store(milesimos, Ordering::Relaxed);
        Ok(())
    }

    fn posicao(&self, p: Ponto) -> io::Result<u64> {
        let conteudo = &self.pedido.conteudo;
        let linha = p.linha.clamp(conteudo.start, conteudo.end);
        if p.caractere == 0 {
            return Ok(linha);
        }
        // Nenhum caractere ocupa mais que 4 bytes.
        let n = p.caractere.saturating_mul(4).min(LINHA_VISUAL) as u64;
        let bytes = self
            .fonte
            .read(linha, n.min(conteudo.end - linha) as usize)?;
        Ok(linha + bytes_de_caracteres(&bytes, self.pedido.enc, p.caractere) as u64)
    }

    /// `None` se a linha começa mais de `limite` bytes antes de `pos`.
    fn inicio_da_linha(&self, pos: u64, limite: u64) -> Result<Option<u64>, Parada> {
        let conteudo = &self.pedido.conteudo;
        let pos = pos.clamp(conteudo.start, conteudo.end);
        let mut ate = pos;
        while ate > conteudo.start {
            if self.comum.parar.load(Ordering::Relaxed) {
                return Err(Parada::Sem(Copiado::Cancelado));
            }
            let de = ate.saturating_sub(BLOCO as u64).max(conteudo.start);
            let bytes = self.fonte.read(de, (ate - de) as usize)?;
            if let Some(q) = newline_ends(&bytes, de, self.pedido.enc).last() {
                return Ok(Some(q));
            }
            if pos - de > limite {
                return Ok(None);
            }
            ate = de;
        }
        Ok(Some(conteudo.start))
    }

    /// Fim da linha que contém `pos`, depois da quebra, ou `fim`, se ela passa dele. `None` se
    /// isso fica a mais de `limite` bytes.
    fn fim_da_linha(&self, pos: u64, fim: u64, limite: u64) -> Result<Option<u64>, Parada> {
        let mut de = pos;
        while de < fim {
            if self.comum.parar.load(Ordering::Relaxed) {
                return Err(Parada::Sem(Copiado::Cancelado));
            }
            let n = (fim - de).min((BLOCO as u64) - de % BLOCO as u64);
            let bytes = self.fonte.read(de, n as usize)?;
            if bytes.is_empty() {
                return Err(ficou_menor().into());
            }
            if let Some(q) = newline_ends(&bytes, de, self.pedido.enc).next() {
                return Ok(Some(q));
            }
            de += bytes.len() as u64;
            if de - pos > limite {
                return Ok(None);
            }
        }
        Ok(Some(fim))
    }

    /// Reserva o máximo que o trecho pode ocupar, porque aumentar depois exigiria uma segunda cópia.
    fn reservar(&self) -> io::Result<Texto> {
        // Uma unidade de UTF-16 nunca ocupa menos que isto no arquivo, nem menos que um byte em
        // UTF-8.
        let maximo = (self.trecho.end - self.trecho.start).div_ceil(self.menor_expansao());
        let maximo = usize::try_from(maximo).unwrap_or(usize::MAX);
        let capacidade = maximo.min(self.pedido.limite);
        if capacidade > COPIA_GRANDE {
            self.pedido.da_tela.reduzir(CACHE_DURANTE_A_COPIA);
        }
        Texto::com_capacidade(capacidade)
    }

    fn filtradas(&mut self, f: &Filtro, texto: &mut Texto) -> Result<(), Parada> {
        // Um retrato: se o arquivo crescer, a contagem do fim é refeita.
        let contagem = Mutex::new(travar(&f.contagem).clone());
        if travar(&contagem).examinado_ate() < self.trecho.end {
            return Err(Parada::Sem(Copiado::FiltroIncompleto));
        }
        let Range {
            start: de,
            end: ate,
        } = self.trecho.clone();
        let limite = self.pedido.limite as u64 * self.menor_expansao();
        let primeira = self.inicio_da_linha(de, limite)?.unwrap_or(de);
        let numero = self.varrer(f, |v| numero_em(v, &contagem, primeira))?;
        let mut numero = numero.unwrap_or(0);
        loop {
            let ler = |v: &Varredura| posicoes(v, &contagem, numero, FILTRADAS_POR_VEZ);
            let inicios = self.varrer(f, ler)?;
            for inicio in &inicios {
                if *inicio >= ate {
                    return Ok(());
                }
                self.continuar(*inicio)?;
                let fim = self.fim_da_linha(*inicio, ate, limite)?;
                let fim = fim.ok_or(Parada::Sem(Copiado::Grande))?;
                self.juntar(de.max(*inicio)..fim, texto)?;
            }
            if inicios.is_empty() {
                return Ok(());
            }
            numero += inicios.len() as u64;
        }
    }

    fn varrer<T>(&self, filtro: &Filtro, f: impl FnOnce(&Varredura) -> T) -> T {
        let conteudo = self.pedido.conteudo.clone();
        let enc = self.pedido.enc;
        filtro.filtragem.varrer(&self.fonte, enc, conteudo, 0, f)
    }

    /// Acrescenta ao texto os bytes de `trecho`, que não corta caracteres nas pontas.
    fn juntar(&mut self, trecho: Range<u64>, texto: &mut Texto) -> Result<(), Parada> {
        let mut decodificador = self.pedido.enc.decodificador();
        let mut pos = trecho.start;
        let mut parte = Vec::new();
        while pos < trecho.end {
            self.continuar(pos)?;
            let n = (trecho.end - pos).min(BLOCO as u64 - pos % BLOCO as u64);
            let bytes = self.fonte.read(pos, n as usize)?;
            if (bytes.len() as u64) < n {
                return Err(ficou_menor().into());
            }
            pos += n;
            let precisa = decodificador.max_utf16_buffer_length(bytes.len());
            parte.resize(precisa.unwrap_or(BLOCO + 16).max(parte.len()), 0);
            let fim = pos == trecho.end;
            let (_, _, n, _) = decodificador.decode_to_utf16(&bytes, &mut parte, fim);
            self.acrescentar(&mut parte[..n], texto)?;
        }
        Ok(())
    }

    fn acrescentar(&mut self, parte: &mut [u16], texto: &mut Texto) -> Result<(), Parada> {
        let bytes = |u: &u16| match u {
            0..0x80 => 1,
            // Cada metade de um caractere de 4 bytes conta 2.
            0x80..0x800 | 0xD800..0xE000 => 2,
            _ => 3,
        };
        self.bytes_do_texto += parte.iter().map(bytes).sum::<usize>();
        if self.bytes_do_texto > self.pedido.limite {
            return Err(Parada::Sem(Copiado::Grande));
        }
        for u in parte.iter_mut().filter(|u| **u == 0) {
            *u = u16::from(b' ');
            self.nulos += 1;
        }
        texto.acrescentar(parte)?;
        Ok(())
    }
}

fn ficou_menor() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "o arquivo ficou menor durante a leitura",
    )
}

#[cfg(test)]
#[path = "copia/testes.rs"]
mod testes;
