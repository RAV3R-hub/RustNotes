//! O texto editado: o original, que não muda, e o que foi escrito por cima dele.
//!
//! O texto é uma lista de pedaços. Cada um é uma faixa do original ou do que foi escrito. Editar
//! só troca pedaços, então o tamanho do arquivo não importa.

use std::io;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use crate::pacote::temporario::Temporario;
use crate::source::{ByteSource, FileSource};

/// Quanto do que foi escrito fica na memória. O resto vai para um temporário.
const NA_MEMORIA: usize = 8 << 20;
/// Acima disto, as mudanças mais antigas não podem mais ser desfeitas.
const MUDANCAS_GUARDADAS: usize = 50_000;
/// Ao salvar, quanto do texto apagado é guardado para ainda dar para desfazer.
const LIMITE_DO_HISTORICO: u64 = 64 << 20;
const BLOCO: usize = 256 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origem {
    Original,
    Escrito,
}

#[derive(Clone, Debug)]
pub(crate) struct Peca {
    pub origem: Origem,
    pub de: u64,
    pub n: u64,
    /// Quantas quebras de linha há nela, quando já se sabe.
    pub quebras: OnceLock<u64>,
}

impl Peca {
    fn nova(origem: Origem, de: u64, n: u64) -> Self {
        Self {
            origem,
            de,
            n,
            quebras: OnceLock::new(),
        }
    }

    /// As duas partes, separadas depois de `n` bytes.
    fn dividir(&self, n: u64) -> (Self, Self) {
        (
            Self::nova(self.origem, self.de, n),
            Self::nova(self.origem, self.de + n, self.n - n),
        )
    }
}

/// Acrescenta sem deixar pedaços vazios nem dois que poderiam ser um.
fn juntar(pecas: &mut Vec<Peca>, nova: Peca) {
    if nova.n == 0 {
        return;
    }
    match pecas.last_mut() {
        Some(p) if p.origem == nova.origem && p.de + p.n == nova.de => {
            let quebras = p.quebras.get().zip(nova.quebras.get()).map(|(a, b)| a + b);
            p.n += nova.n;
            p.quebras = quebras.map_or_else(OnceLock::new, OnceLock::from);
        }
        _ => pecas.push(nova),
    }
}

fn total(pecas: &[Peca]) -> u64 {
    pecas.iter().map(|p| p.n).sum()
}

/// O que foi escrito ou colado, em ordem. Nada sai daqui, para dar para desfazer.
pub(crate) struct Escrito {
    pasta: PathBuf,
    na_memoria: usize,
    estado: RwLock<EstadoDoEscrito>,
}

#[derive(Default)]
struct EstadoDoEscrito {
    /// Depois do que está no temporário.
    cauda: Vec<u8>,
    no_disco: u64,
    temporario: Option<(FileSource, Temporario)>,
}

impl Escrito {
    pub fn novo(pasta: PathBuf) -> Self {
        Self::com_limite(pasta, NA_MEMORIA)
    }

    fn com_limite(pasta: PathBuf, na_memoria: usize) -> Self {
        Self {
            pasta,
            na_memoria,
            estado: RwLock::default(),
        }
    }

    /// Devolve onde ficou. Com um erro, nada muda.
    pub fn acrescentar(&self, dados: &[u8]) -> io::Result<u64> {
        let mut guarda = self.estado.write().unwrap_or_else(PoisonError::into_inner);
        let e = &mut *guarda;
        let de = e.no_disco + e.cauda.len() as u64;
        if e.cauda.len() + dados.len() <= self.na_memoria {
            e.cauda.extend_from_slice(dados);
            return Ok(de);
        }
        if e.temporario.is_none() {
            let t = Temporario::criar(&self.pasta)?;
            e.temporario = Some((t.leitor()?, t));
        }
        if let Some((_, t)) = &e.temporario {
            t.gravar_em(e.no_disco, &e.cauda)?;
            t.gravar_em(de, dados)?;
        }
        e.no_disco = de + dados.len() as u64;
        e.cauda = Vec::new();
        Ok(de)
    }

    fn read_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        let e = self.estado.read().unwrap_or_else(PoisonError::into_inner);
        if pos < e.no_disco {
            let n = buf.len().min((e.no_disco - pos) as usize);
            return match &e.temporario {
                Some((leitor, _)) => leitor.read_at(pos, &mut buf[..n]),
                None => Ok(0),
            };
        }
        let resto = e.cauda.get((pos - e.no_disco) as usize..);
        let resto = resto.unwrap_or_default();
        let n = resto.len().min(buf.len());
        buf[..n].copy_from_slice(&resto[..n]);
        Ok(n)
    }
}

/// O texto como ficou depois de uma mudança. Nunca muda: quem o lê em outra thread pode continuar.
#[derive(Clone)]
pub(crate) struct Editado {
    base: Arc<dyn ByteSource>,
    escrito: Arc<Escrito>,
    pecas: Arc<[Peca]>,
    /// Onde cada pedaço começa.
    inicios: Arc<[u64]>,
    len: u64,
}

impl Editado {
    /// O original, de `len` bytes, sem mudanças.
    pub fn novo(base: Arc<dyn ByteSource>, len: u64, escrito: Arc<Escrito>) -> Self {
        let mut pecas = Vec::new();
        juntar(&mut pecas, Peca::nova(Origem::Original, 0, len));
        Self::com_pecas(base, escrito, pecas)
    }

    fn com_pecas(base: Arc<dyn ByteSource>, escrito: Arc<Escrito>, pecas: Vec<Peca>) -> Self {
        let mut len = 0;
        let mut inicios = Vec::with_capacity(pecas.len());
        for p in &pecas {
            inicios.push(len);
            len += p.n;
        }
        Self {
            base,
            escrito,
            pecas: pecas.into(),
            inicios: inicios.into(),
            len,
        }
    }

    /// O mesmo texto, lendo o original por outro acesso.
    pub fn com_base(&self, base: Arc<dyn ByteSource>) -> Self {
        Self {
            base,
            ..self.clone()
        }
    }

    pub fn tamanho(&self) -> u64 {
        self.len
    }

    /// Onde cada pedaço começa e o que ele é.
    pub fn pecas(&self) -> impl Iterator<Item = (u64, &Peca)> {
        self.inicios.iter().copied().zip(self.pecas.iter())
    }

    /// Troca `faixa` por `novas`. Devolve também o que saiu.
    fn trocar(&self, faixa: Range<u64>, novas: &[Peca]) -> (Self, Vec<Peca>) {
        let mut pecas = Vec::with_capacity(self.pecas.len() + novas.len() + 1);
        let mut saiu = Vec::new();
        let mut resto = Vec::new();
        for (inicio, p) in self.pecas() {
            // Quanto deste pedaço fica antes e até onde vai o que sai.
            let antes = faixa.start.saturating_sub(inicio).min(p.n);
            let sai = faixa.end.saturating_sub(inicio).min(p.n).max(antes);
            if antes == p.n {
                juntar(&mut pecas, p.clone());
            } else if sai == 0 {
                resto.push(p.clone());
            } else {
                let (a, b) = p.dividir(antes);
                let (b, c) = b.dividir(sai - antes);
                juntar(&mut pecas, a);
                juntar(&mut saiu, if b.n == p.n { p.clone() } else { b });
                resto.push(c);
            }
        }
        for p in novas.iter().cloned().chain(resto) {
            juntar(&mut pecas, p);
        }
        let novo = Self::com_pecas(self.base.clone(), self.escrito.clone(), pecas);
        (novo, saiu)
    }

    /// Lê exatamente `n` bytes, ou menos somente no fim do texto.
    pub fn ler(&self, offset: u64, n: usize) -> io::Result<Vec<u8>> {
        let resta = self.len.saturating_sub(offset);
        let n = n.min(usize::try_from(resta).unwrap_or(usize::MAX));
        let mut saida = vec![0; n];
        let mut lidos = 0;
        while lidos < n {
            lidos += self.read_at(offset + lidos as u64, &mut saida[lidos..])?;
        }
        Ok(saida)
    }

    fn ler_peca(&self, p: &Peca, de: u64, buf: &mut [u8]) -> io::Result<usize> {
        let n = (buf.len() as u64).min(p.n - de) as usize;
        let buf = &mut buf[..n];
        match p.origem {
            Origem::Original => self.base.read_at(p.de + de, buf),
            Origem::Escrito => self.escrito.read_at(p.de + de, buf),
        }
    }

    /// Como `ler`, mas o que não existe mais no original vira zeros: quem escreveu algo ainda
    /// precisa ver e copiar.
    pub fn ler_para_a_tela(&self, offset: u64, n: usize) -> io::Result<Vec<u8>> {
        let resta = self.len.saturating_sub(offset);
        let mut saida = vec![0; n.min(usize::try_from(resta).unwrap_or(usize::MAX))];
        let mut lidos = 0;
        while lidos < saida.len() {
            let pos = offset + lidos as u64;
            lidos += match self.read_at(pos, &mut saida[lidos..]) {
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    let i = self.inicios.partition_point(|p| *p <= pos) - 1;
                    let fim = self.inicios[i] + self.pecas[i].n;
                    usize::try_from(fim - pos).unwrap_or(usize::MAX)
                }
                r => r?,
            };
        }
        Ok(saida)
    }

    /// Os bytes de um pedaço, em blocos que nunca cortam uma unidade de UTF-16.
    pub fn visitar_peca(
        &self,
        p: &Peca,
        mut f: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut buf = vec![0; (BLOCO as u64).min(p.n) as usize];
        let mut feito = 0;
        while feito < p.n {
            let precisa = (BLOCO as u64).min(p.n - feito) as usize;
            let mut lidos = 0;
            while lidos < precisa {
                match self.ler_peca(p, feito + lidos as u64, &mut buf[lidos..precisa])? {
                    0 => return Err(sumiu()),
                    n => lidos += n,
                }
            }
            f(&buf[..precisa])?;
            feito += precisa as u64;
        }
        Ok(())
    }
}

fn sumiu() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "o arquivo original ficou menor, e uma parte do texto se perdeu",
    )
}

impl ByteSource for Editado {
    fn len(&self) -> io::Result<u64> {
        Ok(self.len)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let i = self.inicios.partition_point(|p| *p <= offset) - 1;
        match self.ler_peca(&self.pecas[i], offset - self.inicios[i], buf)? {
            // Devolver 0 diria que o texto acabou aqui.
            0 => Err(sumiu()),
            n => Ok(n),
        }
    }
}

/// Onde o cursor e o outro lado da seleção estão, em bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub ancora: u64,
    pub foco: u64,
}

impl Cursor {
    pub fn em(pos: u64) -> Self {
        Self {
            ancora: pos,
            foco: pos,
        }
    }

    pub fn faixa(&self) -> Range<u64> {
        self.ancora.min(self.foco)..self.ancora.max(self.foco)
    }
}

/// Mudanças seguidas do mesmo modo são desfeitas juntas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modo {
    Digitar,
    ApagarAntes,
    ApagarDepois,
    /// Colar, recortar e o que mais deve ser desfeito sozinho.
    Unico,
}

#[derive(Clone, Debug)]
struct Mudanca {
    pos: u64,
    saiu: Vec<Peca>,
    entrou: Vec<Peca>,
    antes: Cursor,
    depois: Cursor,
    /// `None` se a próxima mudança não pode se juntar a esta.
    modo: Option<Modo>,
}

/// O que uma mudança fez: em `pos`, saíram e entraram estes bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feito {
    pub pos: u64,
    pub saiu: u64,
    pub entrou: u64,
    pub cursor: Cursor,
}

impl Feito {
    /// Para onde foi o que estava em `p`.
    pub fn mover(&self, p: u64) -> u64 {
        if p <= self.pos {
            p
        } else if p >= self.pos + self.saiu {
            p - self.saiu + self.entrou
        } else {
            self.pos + self.entrou
        }
    }
}

/// O texto editado e como voltar atrás.
pub(crate) struct Edicao {
    pub texto: Arc<Editado>,
    feitas: Vec<Mudanca>,
    desfeitas: Vec<Mudanca>,
    /// Quantas mudanças o arquivo salvo tem. `None` se não dá mais para voltar a ele.
    salvo_com: Option<usize>,
    limite: usize,
}

impl Edicao {
    pub fn nova(texto: Editado) -> Self {
        Self {
            texto: Arc::new(texto),
            feitas: Vec::new(),
            desfeitas: Vec::new(),
            salvo_com: Some(0),
            limite: MUDANCAS_GUARDADAS,
        }
    }

    pub fn modificado(&self) -> bool {
        self.salvo_com != Some(self.feitas.len())
    }

    pub fn da_para_desfazer(&self) -> bool {
        !self.feitas.is_empty()
    }

    pub fn da_para_refazer(&self) -> bool {
        !self.desfeitas.is_empty()
    }

    /// Troca `faixa` por `dados`, que têm estas quebras de linha. Com um erro, o texto continua
    /// como estava.
    pub fn trocar(
        &mut self,
        faixa: Range<u64>,
        dados: &[u8],
        quebras: u64,
        modo: Modo,
        antes: Cursor,
    ) -> io::Result<Feito> {
        let faixa = faixa.start.min(self.texto.len)..faixa.end.min(self.texto.len);
        let n = dados.len() as u64;
        let depois = Cursor::em(faixa.start + n);
        let feito = Feito {
            pos: faixa.start,
            saiu: faixa.end - faixa.start,
            entrou: n,
            cursor: depois,
        };
        if faixa.is_empty() && dados.is_empty() {
            return Ok(feito);
        }
        let mut entrou = Vec::new();
        if n > 0 {
            let de = self.texto.escrito.acrescentar(dados)?;
            let nova = Peca::nova(Origem::Escrito, de, n);
            entrou.push(Peca {
                quebras: quebras.into(),
                ..nova
            });
        }
        let (texto, saiu) = self.texto.trocar(faixa.clone(), &entrou);
        self.texto = Arc::new(texto);
        self.desfeitas.clear();
        if self.salvo_com.is_some_and(|n| n > self.feitas.len()) {
            self.salvo_com = None;
        }
        let nova = Mudanca {
            pos: faixa.start,
            saiu,
            entrou,
            antes,
            depois,
            modo: (modo != Modo::Unico).then_some(modo),
        };
        // O que está salvo precisa continuar sendo um ponto para onde voltar.
        let salvo_aqui = self.salvo_com == Some(self.feitas.len());
        let anterior = self.feitas.last_mut().filter(|_| !salvo_aqui);
        if let Some(nova) = unir(anterior, nova) {
            self.feitas.push(nova);
        }
        if self.feitas.len() > self.limite {
            self.feitas.remove(0);
            self.salvo_com = self.salvo_com.and_then(|n| n.checked_sub(1));
        }
        Ok(feito)
    }

    /// A próxima mudança será desfeita separada das anteriores.
    pub fn separar(&mut self) {
        if let Some(m) = self.feitas.last_mut() {
            m.modo = None;
        }
    }

    pub fn desfazer(&mut self) -> Option<Feito> {
        let m = self.feitas.pop()?;
        let feito = Feito {
            pos: m.pos,
            saiu: total(&m.entrou),
            entrou: total(&m.saiu),
            cursor: m.antes,
        };
        let faixa = m.pos..m.pos + feito.saiu;
        self.texto = Arc::new(self.texto.trocar(faixa, &m.saiu).0);
        self.desfeitas.push(m);
        self.separar();
        Some(feito)
    }

    pub fn refazer(&mut self) -> Option<Feito> {
        let mut m = self.desfeitas.pop()?;
        let feito = Feito {
            pos: m.pos,
            saiu: total(&m.saiu),
            entrou: total(&m.entrou),
            cursor: m.depois,
        };
        let faixa = m.pos..m.pos + feito.saiu;
        self.texto = Arc::new(self.texto.trocar(faixa, &m.entrou).0);
        m.modo = None;
        self.feitas.push(m);
        Some(feito)
    }

    /// Depois de salvar o texto em um arquivo, que agora é o original: leva junto o que dá para
    /// desfazer. O texto apagado estava no original antigo e precisa ser copiado. `false` se ele
    /// era grande demais, e então não dá mais para desfazer.
    pub fn continuar_em(&self, base: Arc<dyn ByteSource>, len: u64) -> io::Result<(Self, bool)> {
        let novo = Editado::novo(base, len, self.texto.escrito.clone());
        let mudancas = self.feitas.iter().chain(&self.desfeitas);
        let guardadas = mudancas.flat_map(|m| m.saiu.iter().chain(&m.entrou));
        let do_original = guardadas.filter(|p| p.origem == Origem::Original);
        if do_original.map(|p| p.n).sum::<u64>() > LIMITE_DO_HISTORICO {
            return Ok((Self::nova(novo), false));
        }
        let feitas = self.levar(&self.feitas)?;
        let edicao = Self {
            texto: Arc::new(novo),
            salvo_com: Some(feitas.len()),
            feitas,
            desfeitas: self.levar(&self.desfeitas)?,
            limite: self.limite,
        };
        Ok((edicao, true))
    }

    fn levar(&self, mudancas: &[Mudanca]) -> io::Result<Vec<Mudanca>> {
        let levar = |m: &Mudanca| {
            Ok(Mudanca {
                saiu: self.copiar(&m.saiu)?,
                entrou: self.copiar(&m.entrou)?,
                modo: None,
                ..m.clone()
            })
        };
        mudancas.iter().map(levar).collect()
    }

    /// Os mesmos bytes, sem depender do original.
    fn copiar(&self, pecas: &[Peca]) -> io::Result<Vec<Peca>> {
        let mut saida = Vec::new();
        for p in pecas {
            if p.origem == Origem::Escrito {
                juntar(&mut saida, p.clone());
                continue;
            }
            self.texto.visitar_peca(p, |bytes| {
                let de = self.texto.escrito.acrescentar(bytes)?;
                let n = bytes.len() as u64;
                juntar(&mut saida, Peca::nova(Origem::Escrito, de, n));
                Ok(())
            })?;
        }
        Ok(saida)
    }
}

/// Junta `nova` à anterior, se for uma continuação dela. Se não, devolve `nova`.
fn unir(anterior: Option<&mut Mudanca>, nova: Mudanca) -> Option<Mudanca> {
    let Some(a) = anterior.filter(|a| a.modo.is_some() && a.modo == nova.modo) else {
        return Some(nova);
    };
    match nova.modo {
        Some(Modo::Digitar) if nova.saiu.is_empty() && a.pos + total(&a.entrou) == nova.pos => {
            for p in nova.entrou {
                juntar(&mut a.entrou, p);
            }
        }
        Some(Modo::ApagarAntes)
            if nova.entrou.is_empty()
                && a.entrou.is_empty()
                && nova.pos + total(&nova.saiu) == a.pos =>
        {
            let depois = std::mem::replace(&mut a.saiu, nova.saiu);
            for p in depois {
                juntar(&mut a.saiu, p);
            }
            a.pos = nova.pos;
        }
        Some(Modo::ApagarDepois)
            if nova.entrou.is_empty() && a.entrou.is_empty() && nova.pos == a.pos =>
        {
            for p in nova.saiu {
                juntar(&mut a.saiu, p);
            }
        }
        _ => return Some(nova),
    }
    a.depois = nova.depois;
    None
}

#[cfg(test)]
mod testes;
