//! Descompacta em sequência, a partir do início ou de um ponto guardado antes.

use std::io;
use std::ops::Range;
use std::sync::Arc;

use deflate64::InflaterManaged;
use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::inflate_flags::{
    TINFL_FLAG_HAS_MORE_INPUT, TINFL_FLAG_IGNORE_ADLER32, TINFL_FLAG_STOP_ON_BLOCK_BOUNDARY,
};
use miniz_oxide::inflate::core::{BlockBoundaryState, DecompressorOxide, decompress};
use miniz_oxide::inflate::decompress_to_vec_with_limit;

use crate::source::ByteSource;

/// Saída circular; precisa ser potência de 2 e maior que a janela.
const ANEL: usize = 128 << 10;
/// O deflate só repete o que está nos últimos 32 KB.
const JANELA: usize = 32 << 10;
const ENTRADA: usize = 64 << 10;
/// Depois de ler isto do pacote sem nenhum texto, `proximo` devolve um trecho vazio.
const SEM_TEXTO: u64 = 1 << 20;
/// Limite do nome e do comentário no cabeçalho do gzip.
const CAMPO_MAXIMO: usize = 64 << 10;
/// Um ponto do Deflate64 tem até 131 KB antes de ser comprimido.
const PONTO_MAXIMO: usize = 256 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Metodo {
    Gzip,
    Deflate,
    Deflate64,
}

/// De onde a leitura pode ser retomada.
pub(crate) struct Ponto {
    /// Posição no arquivo do pacote.
    pub dentro: u64,
    /// Posição no texto.
    pub fora: u64,
    /// O final do texto anterior, comprimido.
    janela: Box<[u8]>,
    estado: Estado,
}

enum Estado {
    /// Do início do pacote.
    Inicio,
    /// Entre dois blocos, bastam os bits que sobraram do último byte.
    Bloco {
        bits: u8,
        valor: u8,
    },
    Completo(Box<DecompressorOxide>),
    /// No Deflate64, o estado está junto com a janela.
    NaJanela,
}

impl Ponto {
    pub fn inicio(faixa: &Range<u64>) -> Self {
        Self {
            dentro: faixa.start,
            fora: 0,
            janela: Box::default(),
            estado: Estado::Inicio,
        }
    }

    pub fn bytes(&self) -> usize {
        let estado = match self.estado {
            Estado::Completo(_) => size_of::<DecompressorOxide>(),
            _ => 0,
        };
        // A contagem de referências e o lugar na lista
        size_of::<Self>() + 24 + self.janela.len() + estado
    }
}

enum Motor {
    Deflate(Box<DecompressorOxide>),
    Deflate64(Box<InflaterManaged>),
}

impl Motor {
    fn novo(metodo: Metodo) -> Self {
        match metodo {
            Metodo::Deflate64 => Self::Deflate64(Box::new(InflaterManaged::new())),
            _ => Self::Deflate(Box::default()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fase {
    Cabecalho,
    Dados,
    Rodape,
    Fim,
}

struct Conferencia {
    crc: crc32fast::Hasher,
    bytes: u64,
    /// O que o `.zip` declara; o gzip traz isto depois de cada membro.
    esperado: Option<(u32, u64)>,
}

pub(crate) struct Fluxo {
    entrada: Arc<dyn ByteSource>,
    faixa: Range<u64>,
    metodo: Metodo,
    motor: Motor,
    fase: Fase,
    /// Bytes do pacote ainda não usados: `buf[ini..fim]`. `pos` é a posição logo depois deles.
    buf: Vec<u8>,
    ini: usize,
    fim: usize,
    pos: u64,
    anel: Vec<u8>,
    /// Onde o próximo trecho será escrito.
    o: usize,
    trecho: Range<usize>,
    /// Posição no texto, depois do trecho.
    fora: u64,
    /// Bits pendentes, quando a leitura está entre dois blocos.
    fronteira: Option<(u8, u8)>,
    conferencia: Option<Conferencia>,
    dano: Option<&'static str>,
}

pub(crate) fn incompleto() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "o pacote está incompleto: falta o final",
    )
}

pub(crate) fn danificado() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "há um trecho danificado no pacote",
    )
}

/// O erro é do conteúdo do pacote, e não da leitura do arquivo?
pub(crate) fn e_do_pacote(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData
    )
}

impl Fluxo {
    pub fn novo(entrada: Arc<dyn ByteSource>, faixa: Range<u64>, metodo: Metodo) -> Self {
        Self {
            entrada,
            pos: faixa.start,
            motor: Motor::novo(metodo),
            fase: match metodo {
                Metodo::Gzip => Fase::Cabecalho,
                _ if faixa.is_empty() => Fase::Fim,
                _ => Fase::Dados,
            },
            faixa,
            metodo,
            buf: vec![0; ENTRADA],
            ini: 0,
            fim: 0,
            anel: vec![0; ANEL],
            o: 0,
            trecho: 0..0,
            fora: 0,
            fronteira: Some((0, 0)),
            conferencia: None,
            dano: None,
        }
    }

    /// Confere o texto com o que o pacote declara. Só vale desde o início.
    pub fn conferindo(mut self, esperado: Option<(u32, u64)>) -> Self {
        self.conferencia = Some(Conferencia {
            crc: crc32fast::Hasher::new(),
            bytes: 0,
            esperado,
        });
        self
    }

    pub fn retomar(
        entrada: Arc<dyn ByteSource>,
        faixa: Range<u64>,
        metodo: Metodo,
        ponto: &Ponto,
    ) -> io::Result<Self> {
        let mut f = Self::novo(entrada, faixa, metodo);
        if matches!(ponto.estado, Estado::Inicio) {
            return Ok(f);
        }
        f.pos = ponto.dentro;
        f.fora = ponto.fora;
        let janela = decompress_to_vec_with_limit(&ponto.janela, PONTO_MAXIMO)
            .map_err(|_| io::Error::other("ponto de retomada inválido"))?;
        match &ponto.estado {
            Estado::Inicio => {}
            Estado::NaJanela => {
                if let Motor::Deflate64(m) = &mut f.motor {
                    m.restore_from_checkpoint(&janela)
                        .ok_or_else(|| io::Error::other("ponto de retomada inválido"))?;
                }
                return Ok(f);
            }
            Estado::Bloco { bits, valor } => {
                f.motor = Motor::Deflate(Box::new(DecompressorOxide::from_block_boundary_state(
                    &BlockBoundaryState {
                        num_bits: *bits,
                        bit_buf: *valor,
                        ..Default::default()
                    },
                )));
            }
            Estado::Completo(d) => f.motor = Motor::Deflate(d.clone()),
        }
        f.fase = Fase::Dados;
        f.anel[..janela.len()].copy_from_slice(&janela);
        f.o = janela.len();
        Ok(f)
    }

    /// O último trecho descompactado.
    pub fn trecho(&self) -> &[u8] {
        &self.anel[self.trecho.clone()]
    }

    /// Posição no texto, logo depois do trecho.
    pub fn posicao(&self) -> u64 {
        self.fora
    }

    /// Posição no arquivo do pacote.
    pub fn dentro(&self) -> u64 {
        self.pos - (self.fim - self.ini) as u64
    }

    /// Problema que não impediu a leitura.
    pub fn dano(&self) -> Option<&'static str> {
        self.dano
    }

    /// Descompacta o próximo trecho, que pode ser vazio. `false` é o fim do texto.
    ///
    /// `parar_na_fronteira` termina o trecho no fim do bloco atual, onde um ponto ocupa menos.
    /// Um erro da leitura do arquivo não estraga nada: basta chamar de novo.
    pub fn proximo(&mut self, parar_na_fronteira: bool) -> io::Result<bool> {
        self.trecho = 0..0;
        let limite = self.dentro().saturating_add(SEM_TEXTO);
        loop {
            if self.dentro() >= limite {
                return Ok(true);
            }
            match self.fase {
                Fase::Fim => return Ok(false),
                Fase::Cabecalho | Fase::Rodape => {
                    let volta = self.dentro();
                    let r = if self.fase == Fase::Cabecalho {
                        self.cabecalho()
                    } else {
                        self.rodape()
                    };
                    if let Err(e) = r {
                        (self.pos, self.ini, self.fim) = (volta, 0, 0);
                        return Err(e);
                    }
                    // O começo de um membro também serve de ponto.
                    if parar_na_fronteira && self.fase == Fase::Dados {
                        return Ok(true);
                    }
                }
                Fase::Dados => {
                    self.dados(parar_na_fronteira)?;
                    let n = self.trecho.len();
                    if let Some(c) = &mut self.conferencia {
                        c.crc.update(&self.anel[self.trecho.clone()]);
                        c.bytes += n as u64;
                    }
                    self.fora += n as u64;
                    if self.fase == Fase::Fim {
                        self.conferir_declarado();
                    }
                    if n > 0 || (parar_na_fronteira && self.fronteira.is_some()) {
                        return Ok(true);
                    }
                }
            }
        }
    }

    fn dados(&mut self, parar_na_fronteira: bool) -> io::Result<()> {
        let acabou = !self.encher()?;
        self.fronteira = None;
        let entrada = &self.buf[self.ini..self.fim];
        match &mut self.motor {
            Motor::Deflate(d) => {
                let parar = if parar_na_fronteira {
                    TINFL_FLAG_STOP_ON_BLOCK_BOUNDARY
                } else {
                    0
                };
                let opcoes = TINFL_FLAG_HAS_MORE_INPUT | TINFL_FLAG_IGNORE_ADLER32 | parar;
                let (status, usados, n) = decompress(d, entrada, &mut self.anel, self.o, opcoes);
                self.ini += usados;
                self.trecho = self.o..self.o + n;
                self.o = (self.o + n) % ANEL;
                match status {
                    TINFLStatus::Done => {
                        self.fase = match self.metodo {
                            Metodo::Gzip => Fase::Rodape,
                            _ => Fase::Fim,
                        };
                    }
                    TINFLStatus::BlockBoundary => {
                        let e = d.block_boundary_state();
                        self.fronteira = e.map(|e| (e.num_bits, e.bit_buf));
                    }
                    TINFLStatus::NeedsMoreInput if acabou && n == 0 => return Err(incompleto()),
                    TINFLStatus::NeedsMoreInput | TINFLStatus::HasMoreOutput => {}
                    _ if n > 0 => {} // mostra o que veio antes; o erro se repete na próxima
                    _ => return Err(danificado()),
                }
            }
            Motor::Deflate64(m) => {
                let r = m.inflate(entrada, &mut self.anel);
                self.ini += r.bytes_consumed;
                self.trecho = 0..r.bytes_written;
                if m.errored() {
                    if r.bytes_written == 0 {
                        return Err(danificado());
                    }
                } else if m.finished() {
                    self.fase = Fase::Fim;
                } else if acabou && r.bytes_written == 0 {
                    return Err(incompleto());
                }
            }
        }
        Ok(())
    }

    fn conferir_declarado(&mut self) {
        if let Some(c) = &self.conferencia
            && let Some((crc, bytes)) = c.esperado
            && (c.bytes != bytes || c.crc.clone().finalize() != crc)
        {
            self.dano = Some("o conteúdo não confere com o que o pacote declara");
        }
    }

    /// Um ponto na posição atual. Sem `completo`, só se a leitura estiver entre dois blocos.
    pub fn ponto(&self, completo: bool) -> Option<Ponto> {
        if self.fase != Fase::Dados {
            return None;
        }
        let (dentro, fora, janela, estado) = match &self.motor {
            Motor::Deflate64(m) => match m.checkpoint() {
                Some((dados, onde)) => (
                    self.faixa.start + onde.input_bytes_to_skip,
                    onde.output_bytes_already_returned,
                    dados,
                    Estado::NaJanela,
                ),
                None => return None,
            },
            Motor::Deflate(d) => {
                let estado = match self.fronteira {
                    Some((bits, valor)) => Estado::Bloco { bits, valor },
                    None if completo => Estado::Completo(d.clone()),
                    None => return None,
                };
                let mut janela = Vec::with_capacity(JANELA);
                let de = (self.o + ANEL - JANELA) % ANEL;
                janela.extend_from_slice(&self.anel[de..ANEL.min(de + JANELA)]);
                janela.extend_from_slice(&self.anel[..JANELA - janela.len()]);
                (self.dentro(), self.fora, janela, estado)
            }
        };
        Some(Ponto {
            dentro,
            fora,
            janela: compress_to_vec(&janela, 1).into(),
            estado,
        })
    }

    /// Garante bytes para usar. `false` é o fim do pacote.
    fn encher(&mut self) -> io::Result<bool> {
        if self.ini < self.fim {
            return Ok(true);
        }
        let falta = self.faixa.end.saturating_sub(self.pos);
        let n = usize::try_from(falta).unwrap_or(ENTRADA).min(ENTRADA);
        if n == 0 {
            return Ok(false);
        }
        let lidos = self.entrada.read_at(self.pos, &mut self.buf[..n])?;
        (self.ini, self.fim) = (0, lidos);
        self.pos += lidos as u64;
        Ok(lidos > 0)
    }

    fn talvez_byte(&mut self) -> io::Result<Option<u8>> {
        if !self.encher()? {
            return Ok(None);
        }
        self.ini += 1;
        Ok(Some(self.buf[self.ini - 1]))
    }

    fn byte(&mut self) -> io::Result<u8> {
        self.talvez_byte()?.ok_or_else(incompleto)
    }

    fn u32(&mut self) -> io::Result<u32> {
        let mut b = [0; 4];
        for x in &mut b {
            *x = self.byte()?;
        }
        Ok(u32::from_le_bytes(b))
    }

    fn cabecalho(&mut self) -> io::Result<()> {
        let primeiro = self.dentro() == self.faixa.start;
        // Alguns programas completam o arquivo com zeros.
        let mut zeros = 0;
        let inicio = loop {
            match self.talvez_byte()? {
                Some(0) if !primeiro => zeros += 1,
                b => break b,
            }
            if zeros == ENTRADA {
                return Ok(()); // continua na próxima chamada
            }
        };
        let Some(inicio) = inicio else {
            if primeiro {
                return Err(incompleto());
            }
            self.fase = Fase::Fim;
            return Ok(());
        };
        if inicio != 0x1F || (primeiro || self.encher()?) && self.byte()? != 0x8B {
            if primeiro {
                return Err(danificado());
            }
            self.dano = Some("há dados desconhecidos depois do fim do texto");
            self.fase = Fase::Fim;
            return Ok(());
        }
        let metodo = self.byte()?;
        let campos = self.byte()?;
        if metodo != 8 || campos & 0b1110_0000 != 0 {
            return Err(danificado());
        }
        for _ in 0..6 {
            self.byte()?; // data, nível e sistema
        }
        if campos & 4 != 0 {
            let n = u16::from_le_bytes([self.byte()?, self.byte()?]);
            for _ in 0..n {
                self.byte()?;
            }
        }
        for campo in [8, 16] {
            let mut n = 0;
            while campos & campo != 0 && self.byte()? != 0 {
                n += 1;
                if n > CAMPO_MAXIMO {
                    return Err(danificado());
                }
            }
        }
        if campos & 2 != 0 {
            self.byte()?;
            self.byte()?;
        }
        self.motor = Motor::novo(self.metodo);
        self.fronteira = Some((0, 0));
        if let Some(c) = &mut self.conferencia {
            (c.crc, c.bytes) = (crc32fast::Hasher::new(), 0);
        }
        self.fase = Fase::Dados;
        Ok(())
    }

    fn rodape(&mut self) -> io::Result<()> {
        let (crc, tamanho) = (self.u32()?, self.u32()?);
        if let Some(c) = &self.conferencia
            // O gzip só guarda os 32 bits de baixo do tamanho.
            && (c.crc.clone().finalize() != crc || c.bytes as u32 != tamanho)
        {
            self.dano = Some("a conferência falhou, e há trechos errados no texto");
        }
        self.fase = Fase::Cabecalho;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod testes;
