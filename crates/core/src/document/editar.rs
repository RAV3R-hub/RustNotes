//! O documento com a edição ligada: o texto é o editado, e o arquivo do disco não muda até alguém
//! salvar.

use std::cell::{Ref, RefCell};
use std::ops::Deref;

use super::*;
use crate::edicao::{Cursor, Edicao, Editado, Escrito, Feito, Modo, Origem, Peca};
use crate::encoding::bytes_de_caracteres;
use crate::pacote::temporario::{Local, espaco_livre};
use crate::salvar::{Aceito, Onde, Original, Pedido, Pontos, Salvando, Salvo};

/// Quanto uma palavra pode ter, ao andar por palavras.
const PALAVRA: usize = 4096;
/// Uma linha maior que isto não é selecionada inteira pela margem.
const LINHA_INTEIRA: u64 = 64 << 20;

pub(super) struct EmEdicao {
    edicao: Edicao,
    original: Arc<Original>,
    _segura: Option<Segura>,
    /// A quebra de linha que o arquivo usa.
    quebra: &'static str,
    /// Muda a cada mudança no texto.
    revisao: u64,
    buscas: RefCell<Buscas>,
}

/// Busca e filtro sobre o texto editado. Enquanto nada mudou, os do original servem.
#[derive(Default)]
struct Buscas {
    tarefas: Option<Tarefas>,
    /// A revisão do texto que elas leem.
    revisao: u64,
    termo: Option<Arc<Padrao>>,
}

/// As varreduras do texto que está na tela.
pub(super) enum Ativas<'a> {
    DoOriginal(&'a Tarefas),
    DoEditado(Ref<'a, Tarefas>),
}

impl Deref for Ativas<'_> {
    type Target = Tarefas;
    fn deref(&self) -> &Tarefas {
        match self {
            Self::DoOriginal(t) => t,
            Self::DoEditado(t) => t,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EstadoDaEdicao {
    pub modificado: bool,
    pub desfazer: bool,
    pub refazer: bool,
    pub revisao: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direcao {
    Antes,
    Depois,
}

/// Quanto o cursor anda.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passo {
    Caractere(Direcao),
    Palavra(Direcao),
    /// O começo ou o fim da linha visual.
    Linha(Direcao),
    Texto(Direcao),
}

impl EmEdicao {
    fn texto(&self) -> &Arc<Editado> {
        &self.edicao.texto
    }
}

/// O texto para uma cópia, que lê em blocos maiores que a seleção. Se o original ficou menor, a
/// falta só é um erro dentro do que será copiado.
struct ParaCopiar {
    texto: Editado,
    copiado: Range<u64>,
}

impl ByteSource for ParaCopiar {
    fn len(&self) -> io::Result<u64> {
        self.texto.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let lido = self.texto.read_at(offset, buf);
        let sumiu = |e: &io::Error| e.kind() == io::ErrorKind::UnexpectedEof;
        if !lido.as_ref().is_err_and(sumiu) || self.copiado.contains(&offset) {
            return lido;
        }
        let mut n = buf.len();
        if offset < self.copiado.start {
            let antes = self.copiado.start - offset;
            n = n.min(usize::try_from(antes).unwrap_or(usize::MAX));
        }
        let zeros = self.texto.ler_para_a_tela(offset, n)?;
        buf[..zeros.len()].copy_from_slice(&zeros);
        Ok(zeros.len())
    }
}

impl Document {
    /// Liga a edição. O erro é uma mensagem pronta para a tela.
    pub fn permitir_edicao(&mut self) -> Result<(), String> {
        if self.edicao.is_some() {
            return Ok(());
        }
        if self.em_pacote() {
            return Err("Um arquivo dentro de um pacote não pode ser editado.".into());
        }
        let Some(arquivo) = self.arquivo.clone() else {
            return Err(
                "Não dá para saber qual é este arquivo no disco, e por isso ele não pode \
                        ser editado."
                    .into(),
            );
        };
        if self.filter_status().is_some() {
            return Err("Limpe os filtros para editar.".into());
        }
        let ler = |e: io::Error| format!("Não foi possível ler o arquivo: {e}");
        // Para salvar, é preciso que o arquivo aberto seja sempre o mesmo.
        let segura = self.segurar().map_err(ler)?;
        match self.conferir().map_err(ler)? {
            Mudanca::Nenhuma | Mudanca::Cresceu { .. } => {}
            _ => return Err("O arquivo mudou no disco. Recarregue antes de editar.".into()),
        }
        // Daqui em diante, o que aparece tem que ser o que está no disco.
        self.cache.esvaziar();
        let original = Original::novo(arquivo, self.fundo_direto.clone(), self.len).map_err(ler)?;
        let quebra = self.quebra_do_arquivo().map_err(ler)?;
        let escrito = Arc::new(Escrito::novo(Local::padrao().pasta));
        let base: Arc<dyn ByteSource> = self.cache.clone();
        self.edicao = Some(Box::new(EmEdicao {
            edicao: Edicao::nova(Editado::novo(base, self.len, escrito)),
            original: Arc::new(original),
            _segura: segura,
            quebra,
            revisao: 0,
            buscas: RefCell::default(),
        }));
        Ok(())
    }

    /// Volta a mostrar o arquivo como está no disco. O que foi escrito se perde.
    ///
    /// O filtro e a busca precisam ser definidos de novo.
    pub fn encerrar_edicao(&mut self) {
        if let Some(e) = self.edicao.take() {
            self.copia = None;
            self.len = e.original.len;
        }
    }

    /// `None` se a edição não está ligada.
    pub fn edicao(&self) -> Option<EstadoDaEdicao> {
        let e = self.edicao.as_ref()?;
        Some(EstadoDaEdicao {
            modificado: e.edicao.modificado(),
            desfazer: e.edicao.da_para_desfazer(),
            refazer: e.edicao.da_para_refazer(),
            revisao: e.revisao,
        })
    }

    pub(super) fn len_no_disco(&self) -> u64 {
        self.edicao.as_ref().map_or(self.len, |e| e.original.len)
    }

    fn quebra_do_arquivo(&self) -> io::Result<&'static str> {
        let bytes = self.cache.read(0, AMOSTRA)?;
        let texto = self.enc.decodificar(&bytes);
        Ok(match texto.find('\n') {
            Some(i) if !texto[..i].ends_with('\r') => "\n",
            _ => "\r\n",
        })
    }

    /// Só para mostrar: o que sumiu do original aparece como caracteres nulos.
    pub(super) fn ler(&self, offset: u64, n: usize) -> io::Result<Vec<u8>> {
        match &self.edicao {
            Some(e) => e.texto().ler_para_a_tela(offset, n),
            None => self.cache.read(offset, n),
        }
    }

    pub(super) fn fonte_da_tela(&self) -> &dyn ByteSource {
        match &self.edicao {
            Some(e) => &**e.texto(),
            None => &*self.cache,
        }
    }

    /// De onde uma cópia lê, e onde olhar antes.
    ///
    /// Ao editar, `faixa` passa a dizer os lugares em bytes: o que pode faltar é decidido por ela.
    pub(super) fn fontes_da_copia(
        &self,
        faixa: &mut Faixa,
    ) -> (Arc<dyn ByteSource>, Arc<BlockCache>) {
        match &self.edicao {
            Some(e) => {
                let texto = e.texto().com_base(self.fundo.clone());
                let lugar = |p| self.posicao(p);
                let copiado = match (lugar(faixa.de), lugar(faixa.ate)) {
                    (Ok(de), Ok(ate)) if !faixa.linhas_inteiras => {
                        let em = |linha| Ponto {
                            linha,
                            caractere: 0,
                        };
                        (faixa.de, faixa.ate) = (em(de), em(ate));
                        de..ate
                    }
                    _ => 0..u64::MAX,
                };
                let fonte: Arc<dyn ByteSource> = Arc::new(ParaCopiar { texto, copiado });
                (fonte.clone(), Arc::new(BlockCache::new(fonte, BLOCO, 0)))
            }
            None => (self.fundo.clone(), self.cache.clone()),
        }
    }

    /// Ao editar, dá para escrever depois da última quebra: 1 se essa linha vazia existe.
    pub(super) fn linha_vazia_no_fim(&self) -> io::Result<u64> {
        if self.edicao.is_none() {
            return Ok(0);
        }
        let de = self.len.saturating_sub(2).max(self.inicio());
        let bytes = self.ler(de, 2)?;
        let vazia = bytes.is_empty() || newline_ends(&bytes, de, self.enc).any(|q| q == self.len);
        Ok(u64::from(vazia))
    }

    // Busca e filtro.

    pub(super) fn ativas(&self) -> Ativas<'_> {
        let do_editado = self.edicao.as_ref().and_then(|e| {
            let buscas = e.buscas.borrow();
            Ref::filter_map(buscas, |b| b.tarefas.as_ref()).ok()
        });
        do_editado.map_or(Ativas::DoOriginal(&self.tarefas), Ativas::DoEditado)
    }

    /// As de agora, mesmo que o texto tenha acabado de mudar.
    pub(super) fn tarefas_do_texto(&self) -> Ativas<'_> {
        self.atualizar_busca();
        self.ativas()
    }

    pub(super) fn lembrar_busca(&self, termo: &Option<Arc<Padrao>>) {
        if let Some(e) = &self.edicao {
            e.buscas.borrow_mut().termo.clone_from(termo);
        }
    }

    /// O texto mudou depois que a busca começou.
    pub fn busca_antiga(&self) -> bool {
        let e = self.edicao.as_ref();
        e.is_some_and(|e| e.buscas.borrow().revisao != e.revisao)
    }

    /// Recomeça a busca, se o texto mudou depois que ela começou.
    pub fn atualizar_busca(&self) {
        let Some(e) = &self.edicao else {
            return;
        };
        let mut b = e.buscas.borrow_mut();
        if b.revisao == e.revisao {
            return;
        }
        // A do original, ou a de uma revisão anterior, não serve mais.
        self.tarefas.definir_busca(None);
        b.tarefas = None;
        let inicio = self.inicio();
        let tarefas = Tarefas::iniciar(
            Arc::new(e.texto().com_base(self.fundo.clone())),
            self.enc,
            inicio..self.len.max(inicio),
            Arc::new(RwLock::new(LineIndex::new(inicio, self.enc))),
            false,
            !self.rede,
        );
        tarefas.definir_busca(b.termo.clone());
        b.tarefas = Some(tarefas);
        b.revisao = e.revisao;
    }

    // Números das linhas.

    /// Quebras em um pedaço inteiro. `None` se essa parte do original ainda não foi indexada.
    fn quebras_da_peca(&self, texto: &Editado, p: &Peca) -> io::Result<Option<u64>> {
        if let Some(n) = p.quebras.get() {
            return Ok(Some(*n));
        }
        let n = self.quebras_ate(texto, p, p.n)?;
        if let Some(n) = n {
            let _ = p.quebras.set(n);
        }
        Ok(n)
    }

    /// Quebras nos primeiros `n` bytes de um pedaço.
    fn quebras_ate(&self, texto: &Editado, p: &Peca, n: u64) -> io::Result<Option<u64>> {
        if p.origem == Origem::Original {
            let antes = self.numero_no_original(p.de)?;
            let depois = self.numero_no_original(p.de + n)?;
            return Ok(depois.zip(antes).map(|(b, a)| b - a));
        }
        let mut quebras = 0;
        let comeco = Peca {
            n,
            quebras: Default::default(),
            ..p.clone()
        };
        texto.visitar_peca(&comeco, |bytes| {
            quebras += newline_ends(bytes, 0, self.enc).count() as u64;
            Ok(())
        })?;
        Ok(Some(quebras))
    }

    pub(super) fn numero_no_editado(&self, e: &EmEdicao, pos: u64) -> io::Result<Option<u64>> {
        let texto = e.texto();
        let mut linha = 0;
        for (inicio, p) in texto.pecas() {
            if pos <= inicio {
                break;
            }
            let quebras = if pos >= inicio + p.n {
                self.quebras_da_peca(texto, p)?
            } else {
                self.quebras_ate(texto, p, pos - inicio)?
            };
            let Some(quebras) = quebras else {
                return Ok(None);
            };
            linha += quebras;
        }
        Ok(Some(linha))
    }

    pub(super) fn achar_no_editado(&self, e: &EmEdicao, line: u64) -> io::Result<LineLookup> {
        let texto = e.texto();
        if line == 0 {
            return Ok(LineLookup::Found(self.inicio()));
        }
        let mut falta = line;
        for (inicio, p) in texto.pecas() {
            let Some(quebras) = self.quebras_da_peca(texto, p)? else {
                return Ok(LineLookup::NotIndexedYet);
            };
            if falta > quebras {
                falta -= quebras;
                continue;
            }
            let achado = if p.origem == Origem::Original {
                let antes = self.numero_no_original(p.de)?.unwrap_or(0);
                match self.quebra_do_original(antes + falta)? {
                    Some(q) => q - p.de,
                    None => return Ok(LineLookup::NotIndexedYet),
                }
            } else {
                let (mut achado, mut feito) = (None, 0);
                texto.visitar_peca(p, |bytes| {
                    for q in newline_ends(bytes, 0, self.enc) {
                        falta = falta.saturating_sub(1);
                        if falta == 0 && achado.is_none() {
                            achado = Some(feito + q);
                        }
                    }
                    feito += bytes.len() as u64;
                    Ok(())
                })?;
                achado.unwrap_or(p.n)
            };
            // Depois da última quebra, existe uma linha vazia, em que dá para escrever.
            return Ok(LineLookup::Found(inicio + achado));
        }
        Ok(LineLookup::OutOfRange)
    }

    /// Onde termina a `n`-ésima quebra do original, contando a partir de 1.
    fn quebra_do_original(&self, n: u64) -> io::Result<Option<u64>> {
        let (marca, indexado) = {
            let i = self.indice();
            (i.before_line(n), i.indexed_to())
        };
        let mut linha = marca.line;
        let mut achado = None;
        self.visitar_quebras(marca.offset, indexado, |q| {
            linha += 1;
            achado = (linha == n).then_some(q);
            achado.is_none()
        })?;
        Ok(achado)
    }

    pub(super) fn contar_no_editado(&self, e: &EmEdicao) -> (u64, bool) {
        let ate_aqui = {
            let i = self.indice();
            if !i.is_finished() {
                return (i.line_count(), false);
            }
            i.line_count()
        };
        // Uma linha sem quebra no fim também conta.
        let ultima = self.linha_vazia_no_fim().map(|vazia| 1 - vazia);
        match self.numero_no_editado(e, self.len) {
            Ok(Some(n)) => (n + ultima.unwrap_or(0), true),
            _ => (ate_aqui, false),
        }
    }

    // O cursor.

    /// Onde fica um lugar da tela, em bytes.
    pub fn posicao(&self, p: Ponto) -> io::Result<u64> {
        if p.linha > self.len {
            return Ok(self.len);
        }
        let linha = self.snap(p.linha)?;
        let conteudo = self.sem_a_quebra(linha)?;
        Ok(linha + bytes_de_caracteres(&conteudo, self.enc, p.caractere) as u64)
    }

    /// Em que lugar da tela esta posição aparece.
    pub fn ponto(&self, pos: u64) -> io::Result<Ponto> {
        let pos = pos.clamp(self.inicio(), self.len.max(self.inicio()));
        let linha = self.snap(pos)?;
        let conteudo = self.sem_a_quebra(linha)?;
        let antes = conteudo.len().min((pos - linha) as usize);
        let texto = self.enc.decodificar(&conteudo[..antes]);
        Ok(Ponto {
            linha,
            caractere: texto.chars().count(),
        })
    }

    /// Do começo da linha que contém `de` ao fim da que contém `ate`, com a quebra. `None` se
    /// ela for longa demais.
    pub fn linhas_inteiras(&self, de: u64, ate: u64) -> io::Result<Option<Range<u64>>> {
        let bloco = BLOCO as u64;
        let mut inicio = de.clamp(self.inicio(), self.len.max(self.inicio()));
        let parte = inicio;
        while inicio > self.inicio() {
            if parte - inicio > LINHA_INTEIRA {
                return Ok(None);
            }
            // Em blocos alinhados, para nunca cortar um caractere de dois bytes.
            let base = ((inicio - 1) / bloco * bloco).max(self.inicio());
            let bytes = self.ler(base, (inicio - base) as usize)?;
            let quebra = newline_ends(&bytes, base, self.enc).last();
            inicio = quebra.unwrap_or(base);
            if quebra.is_some() {
                break;
            }
        }
        let mut fim = ate.clamp(inicio, self.len.max(inicio));
        let parte = fim;
        while fim < self.len {
            if fim - parte > LINHA_INTEIRA {
                return Ok(None);
            }
            let bytes = self.ler(fim, (bloco - fim % bloco) as usize)?;
            let quebra = newline_ends(&bytes, fim, self.enc).next();
            fim = quebra.unwrap_or(fim + bytes.len() as u64);
            if quebra.is_some() || bytes.is_empty() {
                break;
            }
        }
        Ok(Some(inicio..fim))
    }

    /// Nada deste trecho está no arquivo original.
    pub fn so_o_que_foi_escrito(&self, faixa: &Range<u64>) -> bool {
        self.edicao.as_ref().is_some_and(|e| {
            let mut pecas = e.texto().pecas();
            pecas.all(|(inicio, p)| {
                let fora = inicio >= faixa.end || inicio + p.n <= faixa.start;
                fora || p.origem == Origem::Escrito
            })
        })
    }

    /// Os bytes da linha visual que começa em `linha`.
    fn sem_a_quebra(&self, linha: u64) -> io::Result<Vec<u8>> {
        let seguinte = self.depois(linha, 1)?.first().map(|i| i.pos);
        let fim = seguinte.unwrap_or(self.len);
        let mut bytes = self.ler(linha, (fim - linha) as usize)?;
        let n = self.tamanho_da_quebra(&bytes, linha);
        bytes.truncate(bytes.len() - n);
        Ok(bytes)
    }

    /// Quantos bytes a quebra no fim de `bytes` ocupa.
    fn tamanho_da_quebra(&self, bytes: &[u8], base: u64) -> usize {
        let fim = base + bytes.len() as u64;
        let n = if self.enc.is_utf16() { 2 } else { 1 };
        // Só o fim: `base` continua dizendo onde cada unidade começa.
        let de = bytes.len().saturating_sub(n);
        if !newline_ends(&bytes[de..], base + de as u64, self.enc).any(|q| q == fim) {
            return 0;
        }
        let cr = de.checked_sub(n).map(|i| &bytes[i..de]);
        let com_cr = cr.is_some_and(|c| self.enc.decodificar(c) == "\r");
        if com_cr { 2 * n } else { n }
    }

    /// Uma posição entre dois caracteres, e nunca no meio de uma quebra.
    pub fn andar(&self, pos: u64, passo: Passo) -> io::Result<u64> {
        let pos = pos.clamp(self.inicio(), self.len.max(self.inicio()));
        match passo {
            Passo::Caractere(Direcao::Antes) => self.um_antes(pos),
            Passo::Caractere(Direcao::Depois) => self.um_depois(pos),
            Passo::Palavra(d) => self.palavra(pos, d),
            Passo::Linha(Direcao::Antes) => self.snap(pos),
            Passo::Linha(Direcao::Depois) => {
                let linha = self.snap(pos)?;
                let fim = linha + self.sem_a_quebra(linha)?.len() as u64;
                // O fim de uma parte de uma linha longa já é o começo da parte seguinte.
                if fim < self.len && self.snap(fim)? != linha {
                    return self.um_antes(fim);
                }
                Ok(fim)
            }
            Passo::Texto(Direcao::Antes) => Ok(self.inicio()),
            Passo::Texto(Direcao::Depois) => Ok(self.len),
        }
    }

    fn um_depois(&self, pos: u64) -> io::Result<u64> {
        let bytes = self.ler(pos, 8)?;
        let n = bytes_de_caracteres(&bytes, self.enc, 1);
        let dois = bytes_de_caracteres(&bytes, self.enc, 2);
        if self.enc.decodificar(&bytes[..dois]) == "\r\n" {
            return Ok(pos + dois as u64);
        }
        Ok(pos + n as u64)
    }

    fn um_antes(&self, pos: u64) -> io::Result<u64> {
        if pos <= self.inicio() {
            return Ok(pos);
        }
        let de = self.antes(pos, 1)?;
        let bytes = self.ler(de, (pos - de) as usize)?;
        let quebra = self.tamanho_da_quebra(&bytes, de);
        if quebra > 0 {
            return Ok(pos - quebra as u64);
        }
        let n = self.enc.decodificar(&bytes).chars().count();
        Ok(de + bytes_de_caracteres(&bytes, self.enc, n.saturating_sub(1)) as u64)
    }

    /// O caractere entre duas posições vizinhas.
    fn tipo(&self, de: u64, ate: u64) -> io::Result<u8> {
        let bytes = self.ler(de, (ate - de) as usize)?;
        let c = self.enc.decodificar(&bytes).chars().next();
        Ok(match c {
            Some('\r' | '\n') | None => 3,
            Some(c) if c.is_alphanumeric() || c == '_' => 0,
            Some(c) if c.is_whitespace() => 1,
            Some(_) => 2,
        })
    }

    fn palavra(&self, mut pos: u64, direcao: Direcao) -> io::Result<u64> {
        let mut anterior = None;
        for _ in 0..PALAVRA {
            let outra = match direcao {
                Direcao::Antes => self.um_antes(pos)?,
                Direcao::Depois => self.um_depois(pos)?,
            };
            if outra == pos {
                break;
            }
            let tipo = self.tipo(pos.min(outra), pos.max(outra))?;
            let para = match (anterior, direcao) {
                (None, _) => false,
                // Uma quebra é um passo inteiro.
                _ if tipo == 3 => true,
                // Os espaços vão junto com a palavra que vem antes deles.
                (Some(a), Direcao::Depois) => a != tipo && tipo != 1,
                (Some(a), Direcao::Antes) => a != tipo && a != 1,
            };
            if para {
                break;
            }
            pos = outra;
            anterior = Some(tipo);
            if tipo == 3 {
                break;
            }
        }
        Ok(pos)
    }

    // As mudanças. Cada uma devolve o que fez, para quem guarda posições corrigi-las.

    /// Põe `texto` no lugar do que está selecionado. O erro é uma mensagem pronta para a tela.
    pub fn escrever(&mut self, c: Cursor, texto: &str, modo: Modo) -> Result<Feito, String> {
        let quebra = self.edicao.as_ref().map_or("\n", |e| e.quebra);
        let normal = if texto.contains(['\r', '\n']) {
            let so_lf = texto.replace("\r\n", "\n").replace('\r', "\n");
            so_lf.replace('\n', quebra)
        } else {
            texto.to_owned()
        };
        let quebras = normal.matches('\n').count() as u64;
        let dados = self.enc.codificar(&normal).map_err(|c| {
            format!(
                "O caractere “{c}” não existe na codificação deste arquivo (Windows-1252). Nada \
                 foi escrito."
            )
        })?;
        self.trocar(c.faixa(), &dados, quebras, modo, c)
    }

    /// Apaga o que está selecionado ou, sem seleção, o que há até onde o passo leva.
    pub fn apagar(&mut self, c: Cursor, passo: Passo) -> Result<Feito, String> {
        if !c.faixa().is_empty() {
            return self.trocar(c.faixa(), &[], 0, Modo::Unico, c);
        }
        let ate = self
            .andar(c.foco, passo)
            .map_err(|e| format!("Não foi possível ler o arquivo: {e}"))?;
        let modo = match passo {
            Passo::Caractere(Direcao::Antes) => Modo::ApagarAntes,
            Passo::Caractere(Direcao::Depois) => Modo::ApagarDepois,
            _ => Modo::Unico,
        };
        self.trocar(c.foco.min(ate)..c.foco.max(ate), &[], 0, modo, c)
    }

    fn trocar(
        &mut self,
        faixa: Range<u64>,
        dados: &[u8],
        quebras: u64,
        modo: Modo,
        antes: Cursor,
    ) -> Result<Feito, String> {
        if self.filter_status().is_some() {
            // Linhas que ninguém vê poderiam ser apagadas.
            return Err("Limpe os filtros para editar.".into());
        }
        let inicio = self.inicio();
        let certo = |p: u64| {
            let p = p.clamp(inicio, self.len.max(inicio));
            // Um byte que sobra no fim do arquivo não pode deslocar os outros caracteres.
            if self.enc.is_utf16() { p & !1 } else { p }
        };
        let faixa = certo(faixa.start)..certo(faixa.end);
        let Some(e) = &mut self.edicao else {
            return Err("A edição está desligada.".into());
        };
        let feito = e.edicao.trocar(faixa, dados, quebras, modo, antes);
        let feito =
            feito.map_err(|e| format!("Não foi possível guardar o que foi escrito: {e}"))?;
        self.mudou(feito);
        Ok(feito)
    }

    fn mudou(&mut self, feito: Feito) {
        if let Some(e) = &mut self.edicao
            && (feito.saiu, feito.entrou) != (0, 0)
        {
            e.revisao += 1;
            self.len = e.edicao.texto.tamanho();
        }
    }

    pub fn desfazer(&mut self) -> Option<Feito> {
        let feito = self.edicao.as_mut()?.edicao.desfazer()?;
        self.mudou(feito);
        Some(feito)
    }

    pub fn refazer(&mut self) -> Option<Feito> {
        let feito = self.edicao.as_mut()?.edicao.refazer()?;
        self.mudou(feito);
        Some(feito)
    }

    /// O que vier depois será desfeito separado.
    pub fn separar_mudancas(&mut self) {
        if let Some(e) = &mut self.edicao {
            e.edicao.separar();
        }
    }

    // Salvar.

    /// `None` se a edição não está ligada.
    pub fn salvar(&self, aceito: Aceito) -> Option<Salvando> {
        self.salvar_em(Onde::NoOriginal(aceito), Arc::new(espaco_livre))
    }

    pub fn salvar_como(&self, destino: Destino) -> Option<Salvando> {
        self.salvar_em(Onde::Outro(destino), Arc::new(espaco_livre))
    }

    fn salvar_em(&self, onde: Onde, livre: EspacoLivre) -> Option<Salvando> {
        let e = self.edicao.as_ref()?;
        self.vez.liberar();
        let em: Pontos = Box::new(|_| Ok(()));
        let pedido = Pedido {
            // Direto do disco: o cache da tela pode ter o que o arquivo tinha antes.
            texto: e.texto().com_base(self.fundo_direto.clone()),
            enc: self.enc,
            original: e.original.clone(),
            solto: self.solto.clone(),
            livre,
            em,
        };
        Some(Salvando::iniciar(pedido, onde))
    }

    /// Continua a edição de `antes` neste documento, que é o arquivo que acabou de ser salvo.
    /// `false` se não dá mais para desfazer o que veio antes.
    pub fn continuar_edicao(&mut self, antes: &Self, salvo: &Salvo) -> Result<bool, String> {
        if self.enc != antes.enc {
            self.set_encoding(antes.enc);
        }
        self.permitir_edicao()?;
        // Outro programa pode ter trocado o arquivo logo depois.
        let mesmo = self.arquivo.as_ref().map(|a| &a.1) == salvo.identidade.as_ref();
        let (Some(nova), Some(velha)) = (&mut self.edicao, &antes.edicao) else {
            return Ok(false);
        };
        if !mesmo || self.len < salvo.bytes {
            return Ok(false);
        }
        nova.quebra = velha.quebra;
        let levada = velha.edicao.continuar_em(self.cache.clone(), self.len);
        let Ok((edicao, levou)) = levada else {
            return Ok(false);
        };
        nova.edicao = edicao;
        Ok(levou)
    }
}

#[cfg(test)]
#[path = "editar/testes.rs"]
mod testes;
