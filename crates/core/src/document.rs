//! Une leitura, codificação e índice: linhas visíveis, navegação e saltos.
//!
//! Uma linha visual começa no início do conteúdo, logo após uma quebra ou, em linhas longas,
//! em um múltiplo de `SEG` sem quebra nos `SEG` bytes anteriores. Como a decisão depende só
//! dos bytes vizinhos, subir e descer dão sempre o mesmo resultado.

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

mod editar;

pub use editar::{Direcao, EstadoDaEdicao, Passo};

use crate::cabecalho::{Cabecalho, Comeco, Reconhecido, reconhecer};
use crate::cache::BlockCache;
use crate::consulta::Padrao;
use crate::contagem::{self, travar};
use crate::copia::{self, Copia, Copiado, Faixa, Ponto};
use crate::criterio::{Criterios, Registro};
use crate::diagnostico;
use crate::encoding::{TextEncoding, decode_for_display, detect, newline_ends};
use crate::extrair::{self, Extrato};
use crate::gravacao::{self, Aberto, Destino, EspacoLivre};
use crate::index::LineIndex;
use crate::pacote::descompactado::AndamentoDaPassagem;
use crate::pacote::extracao::Extracao;
use crate::pacote::fluxo::incompleto;
use crate::pacote::recorte::Recorte;
use crate::pacote::trecho::{Descompactacao, Trecho};
use crate::procura::data_a_partir;
use crate::solto::{self, Segura, Soltavel, ler_comeco};
use crate::source::{ByteSource, FileSource, Identidade, MemSource, em_rede};
use crate::tarefas::{Alvo, Andamento, Caminho, Leitura, Salto, Sentido, Tarefas};
use crate::varredura::{Varredura, sem_quebra};
use crate::vez::{DaTela, DeFundo, Vez};

const SEG: u64 = 16 << 10;
/// Quanto o início de uma linha visual pode avançar para não cortar um caractere.
const AJUSTE_MAXIMO: u64 = 3;
const BLOCO: usize = 256 << 10;
const LIMITE_DO_CACHE: usize = 16 << 20;
/// Em um pacote, os pontos de retomada ocupam a outra metade.
const LIMITE_DO_CACHE_EM_PACOTE: usize = 8 << 20;
/// Descompactar um `.7z` comum já ocupa 33 MB, e o temporário é rápido de reler.
const LIMITE_DO_CACHE_EXTRAIDO: usize = 2 << 20;
/// Em uma aba que não aparece, qualquer que seja o arquivo.
const LIMITE_DO_CACHE_OCULTO: usize = 1 << 20;
const TRECHO: u64 = 128 << 10;
const AMOSTRA: usize = 64 << 10;
/// Começo do arquivo, guardado para perceber se ele foi reescrito.
const COMECO: u64 = 4 << 10;
/// Na rede, o fim do arquivo só é lido de novo antes disto se a conferência perceber uma mudança:
/// ler por conta própria manteria o arquivo aberto.
const VALIDADE_NA_REDE: Duration = Duration::from_secs(600);
/// Quanto as varreduras esperam depois que a pessoa rola um arquivo da rede.
const PAUSA_NA_REDE: Duration = Duration::from_millis(1500);
/// Quanto esperar pelo começo de um arquivo que está no meio de um pacote.
const ESPERA_DO_COMECO: Duration = Duration::from_secs(5);
/// Em um pacote da rede, quanto texto é preparado além do que está na tela.
const ADIANTE_NA_REDE: u64 = 4 << 20;
/// O mesmo, para um filtro que para depois do período.
const ADIANTE_NO_FILTRO: u64 = 16 << 20;
/// Em quantos lugares do arquivo as datas são conferidas antes de ler só o período.
const PONTOS: u64 = 64;
const PONTOS_NA_REDE: u64 = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub offset: u64,
    /// Começa em 0; `None` se ainda não indexada.
    pub line: Option<u64>,
    /// Continuação de uma linha longa.
    pub continuation: bool,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LineLookup {
    Found(u64),
    NotIndexedYet,
    OutOfRange,
}

/// O que aconteceu com o arquivo desde a última vez que o documento o acompanhou.
#[derive(Debug, PartialEq, Eq)]
pub enum Mudanca {
    Nenhuma,
    Cresceu {
        de: u64,
        para: u64,
    },
    Encolheu,
    /// Mesmo arquivo, com outro conteúdo no começo.
    Reescrito,
    /// O caminho agora leva a outro arquivo.
    Substituido,
}

/// Conferência do arquivo no disco, que pode rodar em outra thread.
pub struct Conferencia {
    arquivo: Option<Arc<(PathBuf, Identidade)>>,
    fonte: Arc<dyn ByteSource>,
    solto: Option<Arc<Soltavel>>,
    len: u64,
    comeco: Vec<u8>,
    /// Tamanho que dispensa reler o começo.
    dispensa: Option<u64>,
}

/// O que uma conferência encontrou.
#[derive(Debug)]
pub struct Conferido {
    pub mudanca: Mudanca,
    tamanho: Option<u64>,
}

impl Conferencia {
    /// Confere só o arquivo que está aberto, mesmo que outro já tenha tomado o nome dele.
    pub(crate) fn do_aberto(self) -> Self {
        Self {
            arquivo: None,
            solto: None,
            dispensa: None,
            ..self
        }
    }

    pub fn executar(&self) -> io::Result<Conferido> {
        let inicio = Instant::now();
        let r = self.conferir();
        diagnostico::anotar("conferir", 0, Duration::ZERO, inicio.elapsed());
        r
    }

    fn conferir(&self) -> io::Result<Conferido> {
        let olhar = |v: solto::Visto| {
            if v.mesmo {
                self.comparar(&*v.fonte, None)
            } else {
                Ok(Conferido {
                    mudanca: Mudanca::Substituido,
                    tamanho: None,
                })
            }
        };
        if let Some(r) = self.solto.as_ref().and_then(|s| s.olhar(olhar)) {
            return r;
        }
        // Durante uma troca, o caminho pode não existir por um instante.
        if let Some((caminho, identidade)) = self.arquivo.as_deref()
            && Identidade::do_caminho(caminho).is_ok_and(|i| i != *identidade)
        {
            return Ok(Conferido {
                mudanca: Mudanca::Substituido,
                tamanho: None,
            });
        }
        self.comparar(&*self.fonte, self.dispensa)
    }

    /// `fonte` leva ao mesmo arquivo.
    fn comparar(&self, fonte: &dyn ByteSource, dispensa: Option<u64>) -> io::Result<Conferido> {
        let atual = fonte.len()?;
        let mudanca = if atual < self.len {
            Mudanca::Encolheu
        } else if dispensa != Some(atual) && ler_comeco(fonte, self.comeco.len())? != self.comeco {
            Mudanca::Reescrito
        } else if atual > self.len {
            Mudanca::Cresceu {
                de: self.len,
                para: atual,
            }
        } else {
            Mudanca::Nenhuma
        };
        Ok(Conferido {
            mudanca,
            tamanho: Some(atual),
        })
    }
}

/// Acessos ao mesmo arquivo do disco. No Windows, as leituras de um mesmo acesso esperam umas
/// pelas outras.
pub(crate) struct Acessos {
    pub tela: Arc<dyn ByteSource>,
    pub fundo: Arc<dyn ByteSource>,
    arquivo: Option<Arc<(PathBuf, Identidade)>>,
    aberto: Arc<Aberto>,
    /// Só na rede.
    solto: Option<Arc<Soltavel>>,
    pub rede: bool,
    inicio: Instant,
    /// Os primeiros bytes, que dizem se é um pacote.
    pub comeco: Vec<u8>,
}

fn abrir_fonte(caminho: &Path, rede: bool) -> io::Result<FileSource> {
    if rede {
        FileSource::open_da_rede(caminho)
    } else {
        FileSource::open(caminho)
    }
}

impl Acessos {
    pub fn abrir(caminho: &Path, rede: bool) -> io::Result<Self> {
        let inicio = Instant::now();
        if rede {
            let solto = Soltavel::do_caminho(caminho, COMECO as usize)?;
            let arquivo = solto
                .identidade()
                .map(|i| Arc::new((caminho.to_owned(), i)));
            let [tela, fundo] = solto.acessos();
            diagnostico::valor("arquivo_de_rede", 1);
            diagnostico::valor("acessos", 2);
            return Ok(Self {
                comeco: solto.comeco().to_vec(),
                tela,
                fundo,
                aberto: gravacao::proteger(caminho, arquivo.clone()),
                arquivo,
                solto: Some(solto),
                rede,
                inicio,
            });
        }
        let fonte = FileSource::open(caminho)?;
        // Sem identidade, em algum disco de rede, só a troca do arquivo deixa de ser percebida.
        let identidade = fonte.identidade().ok();
        let arquivo = identidade.map(|h| Arc::new((caminho.to_owned(), h)));
        let mut acessos = Self {
            comeco: ler_comeco(&fonte, COMECO as usize)?,
            tela: Arc::new(fonte),
            fundo: Arc::new(MemSource(Vec::new())),
            aberto: gravacao::proteger(caminho, arquivo.clone()),
            arquivo,
            solto: None,
            rede,
            inicio,
        };
        acessos.fundo = acessos.mais_um();
        diagnostico::valor("arquivo_de_rede", 0);
        let separados = !Arc::ptr_eq(&acessos.tela, &acessos.fundo);
        diagnostico::valor("acessos", 1 + u64::from(separados));
        Ok(acessos)
    }

    /// Sem saber qual é o arquivo, todos usam os acessos que já existem.
    #[cfg(test)]
    pub fn esquecer_arquivo(&mut self) {
        self.arquivo = None;
    }

    /// Outro acesso, se for do mesmo arquivo: o caminho pode ter sido trocado nesse meio-tempo.
    pub fn mais_um(&self) -> Arc<dyn ByteSource> {
        let outro = self.arquivo.as_deref().and_then(|(caminho, identidade)| {
            let f = abrir_fonte(caminho, self.rede).ok()?;
            (f.identidade().ok()? == *identidade).then_some(f)
        });
        outro.map_or_else(|| self.tela.clone(), |f| Arc::new(f))
    }
}

/// O que é diferente em um documento que está dentro de um pacote.
struct DentroDeUmPacote {
    /// Descompacta o texto; `None` se ele está guardado sem compressão.
    passagem: Option<Trecho>,
    /// As linhas são numeradas pela passagem, e não pelas varreduras.
    numera: bool,
    /// O arquivo do pacote, para perceber mudanças.
    arquivo: Arc<dyn ByteSource>,
    /// O pacote está na rede, mesmo que o texto já esteja no disco.
    rede: bool,
    len: u64,
    /// Falta um pedaço de um texto guardado sem compressão.
    dano: Option<String>,
    parece_texto: bool,
    /// Um salto que espera mais texto.
    salto: Mutex<Option<SaltoPendente>>,
}

struct SaltoPendente {
    de: u64,
    sentido: Sentido,
    /// Tamanho do documento quando a procura parou; `None` enquanto ela não para.
    parou_com: Option<u64>,
}

/// Do que um documento é feito.
struct Partes {
    source: Arc<dyn ByteSource>,
    fundo: Arc<dyn ByteSource>,
    vez: Arc<Vez>,
    enc: Option<TextEncoding>,
    rede: bool,
    comeco: Vec<u8>,
    pacote: Option<DentroDeUmPacote>,
}

pub struct Document {
    source: Arc<dyn ByteSource>,
    /// Acesso das varreduras, que cede a vez à tela.
    fundo: Arc<dyn ByteSource>,
    /// O mesmo acesso, sem ceder a vez.
    fundo_direto: Arc<dyn ByteSource>,
    vez: Arc<Vez>,
    rede: bool,
    arquivo: Option<Arc<(PathBuf, Identidade)>>,
    /// Ninguém grava por cima do arquivo enquanto ele estiver aberto.
    aberto: Option<Arc<Aberto>>,
    /// Só em um arquivo comum da rede: um pacote não cresce.
    solto: Option<Arc<Soltavel>>,
    cache: Arc<BlockCache>,
    enc: TextEncoding,
    /// Escolhida por alguém; não muda com o que chegar depois.
    enc_fixa: bool,
    bom: Option<(TextEncoding, u64)>,
    len: u64,
    comeco: Vec<u8>,
    reconhecido: Reconhecido,
    index: Arc<RwLock<LineIndex>>,
    tarefas: Tarefas,
    copia: Option<Copia>,
    pacote: Option<DentroDeUmPacote>,
    /// Com isto, o texto é o editado, e não o do arquivo.
    edicao: Option<Box<editar::EmEdicao>>,
}

impl Document {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::open_como(path, em_rede(path))
    }

    /// `rede` poupa a conexão: ver `da_rede`.
    pub fn open_como(path: &Path, rede: bool) -> io::Result<Self> {
        Self::de_acessos(Acessos::abrir(path, rede)?)
    }

    /// Um arquivo comum, já aberto.
    pub(crate) fn de_acessos(a: Acessos) -> io::Result<Self> {
        let mut doc = Self::montar(Partes {
            source: a.tela,
            fundo: a.fundo,
            vez: Arc::default(),
            enc: None,
            rede: a.rede,
            comeco: a.comeco,
            pacote: None,
        })?;
        doc.arquivo = a.arquivo;
        doc.aberto = Some(a.aberto);
        doc.solto = a.solto;
        diagnostico::anotar("abrir", doc.len, Duration::ZERO, a.inicio.elapsed());
        Ok(doc)
    }

    /// Um texto dentro de um pacote, compactado ou não.
    pub(crate) fn de_pacote(a: &Acessos, dentro: Dentro, vez: Arc<Vez>) -> io::Result<Self> {
        let inicio = Instant::now();
        let len = a.tela.len()?;
        let mut pacote = DentroDeUmPacote {
            passagem: None,
            numera: false,
            arquivo: a.fundo.clone(),
            rede: a.rede,
            len,
            dano: None,
            parece_texto: true,
            salto: Mutex::default(),
        };
        let extraido = matches!(dentro, Dentro::Extraido(_));
        let (source, fundo): (Arc<dyn ByteSource>, Arc<dyn ByteSource>) = match dentro {
            Dentro::Inteiro(faixa) => {
                pacote.dano = (faixa.end > len).then(|| incompleto().to_string());
                let recorte = |base: &Arc<dyn ByteSource>| {
                    Arc::new(Recorte {
                        base: base.clone(),
                        faixa: faixa.clone(),
                    })
                };
                (recorte(&a.tela), recorte(&a.fundo))
            }
            Dentro::Compactado(de, faixa) => {
                let trecho = Trecho::novo(de, faixa, vez.clone());
                trecho.esperar_o_comeco(ESPERA_DO_COMECO);
                let leitores = trecho.leitores(a);
                pacote.numera = trecho.numera();
                pacote.passagem = Some(trecho);
                leitores
            }
            Dentro::Extraido(extracao) => {
                // Pela rede, a tela lê do disco, e a extração não precisa ceder a vez.
                if !a.rede {
                    extracao.trocar_vez(vez.clone());
                }
                let espera = extracao.espera;
                let trecho = Trecho::Extracao(Arc::new(extracao));
                trecho.esperar_o_comeco(espera);
                let leitores = trecho.leitores(a);
                pacote.passagem = Some(trecho);
                leitores
            }
        };
        let mut doc = Self::montar(Partes {
            source,
            fundo,
            vez,
            enc: None,
            rede: a.rede && !extraido,
            comeco: a.comeco.clone(),
            pacote: Some(pacote),
        })?;
        doc.arquivo = a.arquivo.clone();
        doc.aberto = Some(a.aberto.clone());
        diagnostico::anotar("abrir", len, Duration::ZERO, inicio.elapsed());
        Ok(doc)
    }

    /// `enc` dispensa a detecção automática.
    pub fn from_source(source: Arc<dyn ByteSource>, enc: Option<TextEncoding>) -> io::Result<Self> {
        Self::com_fontes(source.clone(), source, enc)
    }

    /// Dois acessos ao mesmo arquivo: um para a tela e outro para as varreduras.
    pub fn com_fontes(
        source: Arc<dyn ByteSource>,
        fundo: Arc<dyn ByteSource>,
        enc: Option<TextEncoding>,
    ) -> io::Result<Self> {
        Self::de_fontes(source, fundo, enc, false)
    }

    /// Como `com_fontes`, para um arquivo da rede: as linhas só são numeradas quando alguém pede,
    /// porque isso lê o arquivo inteiro, e as varreduras param enquanto a pessoa rola.
    pub fn da_rede(
        source: Arc<dyn ByteSource>,
        fundo: Arc<dyn ByteSource>,
        enc: Option<TextEncoding>,
    ) -> io::Result<Self> {
        Self::de_fontes(source, fundo, enc, true)
    }

    /// Um arquivo da rede que `abrir` abre quantas vezes for preciso.
    pub fn da_rede_por(
        abrir: impl Fn() -> io::Result<solto::Abertura> + Send + Sync + 'static,
        tempos: solto::Tempos,
    ) -> io::Result<Self> {
        let solto = Soltavel::novo(Box::new(abrir), COMECO as usize, tempos)?;
        let [tela, fundo] = solto.acessos();
        let mut doc = Self::da_rede(tela, fundo, None)?;
        doc.solto = Some(solto);
        Ok(doc)
    }

    /// Fecha um arquivo da rede que ninguém está lendo. Devolve `true` se uma conferência agora
    /// diria como ele está no servidor.
    pub fn descansar(&self, acompanhando: bool) -> bool {
        self.solto
            .as_ref()
            .is_none_or(|s| s.descansar(acompanhando))
    }

    /// O arquivo é fechado quando ninguém o lê.
    pub fn descansa(&self) -> bool {
        self.solto.is_some()
    }

    /// Um arquivo da rede está aberto neste instante.
    pub fn aberto(&self) -> bool {
        self.solto.as_ref().is_some_and(|s| s.aberto())
    }

    /// Recarregar agora ainda pode mostrar o tamanho que o Windows guardou.
    pub fn quente(&self) -> bool {
        self.solto.as_ref().is_some_and(|s| s.quente())
    }

    /// Mantém o arquivo aberto enquanto o resultado existir.
    fn segurar(&self) -> io::Result<Option<Segura>> {
        self.solto.as_ref().map(Soltavel::segurar).transpose()
    }

    fn de_fontes(
        source: Arc<dyn ByteSource>,
        fundo: Arc<dyn ByteSource>,
        enc: Option<TextEncoding>,
        rede: bool,
    ) -> io::Result<Self> {
        Self::montar(Partes {
            source,
            fundo,
            vez: Arc::default(),
            enc,
            rede,
            comeco: Vec::new(),
            pacote: None,
        })
    }

    fn montar(partes: Partes) -> io::Result<Self> {
        let Partes {
            source,
            fundo,
            vez,
            enc,
            rede,
            comeco,
            mut pacote,
        } = partes;
        let da_tela = DaTela {
            fonte: source.clone(),
            vez: Arc::clone(&vez),
            rede,
        };
        let fundo_direto = fundo;
        let fundo: Arc<dyn ByteSource> =
            Arc::new(DeFundo::novo(fundo_direto.clone(), vez.clone(), rede));
        let limite = match &pacote {
            Some(p) if matches!(p.passagem, Some(Trecho::Extracao(_))) => LIMITE_DO_CACHE_EXTRAIDO,
            Some(_) => LIMITE_DO_CACHE_EM_PACOTE,
            None => LIMITE_DO_CACHE,
        };
        let mut cache = BlockCache::new(Arc::new(da_tela), BLOCO, limite);
        cache.emprestar_para(&crate::area::ENTREGUES);
        // Em um pacote, quem descompacta avisa quando há mais texto.
        if rede || pacote.is_some() {
            cache.valer_por(VALIDADE_NA_REDE);
        }
        let len = cache.len()?;
        let amostra = cache.read(0, AMOSTRA)?;
        let detectado = detect(&amostra);
        let bom = (detectado.bom_len > 0).then_some((detectado.encoding, detectado.bom_len));
        let enc_fixa = enc.is_some();
        let enc = enc.unwrap_or(detectado.encoding);
        let inicio = inicio_do_conteudo(bom, enc);
        let index = Arc::new(RwLock::new(LineIndex::new(inicio, enc)));
        if let Some(p) = &mut pacote {
            p.parece_texto = parece_texto(&amostra, enc);
            if let Some(passagem) = &p.passagem {
                passagem.iniciar(index.clone(), inicio);
                if !rede {
                    passagem.pedir(u64::MAX);
                }
            }
        }
        let numerar = !rede && pacote.as_ref().is_none_or(|p| !p.numera);
        let tarefas = Tarefas::iniciar(
            fundo.clone(),
            enc,
            inicio..len.max(inicio),
            index.clone(),
            numerar,
            !rede && pacote.is_none(),
        );
        let mut doc = Self {
            source,
            fundo,
            fundo_direto,
            vez,
            rede,
            arquivo: None,
            aberto: None,
            solto: None,
            cache: Arc::new(cache),
            enc,
            enc_fixa,
            bom,
            len,
            comeco,
            reconhecido: reconhecer(depois_do_bom(&amostra, inicio), enc),
            index,
            tarefas,
            copia: None,
            pacote,
            edicao: None,
        };
        doc.guardar_comeco()?;
        Ok(doc)
    }

    /// Tamanho na abertura ou na última vez que o documento acompanhou o arquivo.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Tamanho atual no disco.
    pub fn current_len(&self) -> io::Result<u64> {
        let n = self.source.len()?;
        self.cache.lembrar_tamanho(n);
        Ok(n)
    }

    pub fn encoding(&self) -> TextEncoding {
        self.enc
    }

    /// Troca a codificação e refaz o índice. O filtro e a busca precisam ser definidos de novo.
    pub fn set_encoding(&mut self, enc: TextEncoding) {
        // O que já foi escrito ficaria em outra codificação.
        if self.edicao.is_some() {
            return;
        }
        self.enc_fixa = true;
        self.recomecar(enc);
    }

    fn recomecar(&mut self, enc: TextEncoding) {
        let indexar = !self.rede || self.indexando();
        if let Some(p) = &mut self.pacote {
            p.numera = false;
            *travar(&p.salto) = None;
            if let Some(passagem) = &p.passagem {
                passagem.soltar_indice();
            }
        }
        self.vez.liberar();
        // As varreduras antigas são aguardadas: não podem ficar na fila dos ocultos.
        let oculto = self.vez.ocultar(false);
        self.copia = None;
        self.enc = enc;
        let inicio = self.inicio();
        if let Ok(amostra) = self.cache.read(0, AMOSTRA) {
            self.reconhecido = reconhecer(depois_do_bom(&amostra, inicio), enc);
        }
        self.index = Arc::new(RwLock::new(LineIndex::new(inicio, enc)));
        self.tarefas = Tarefas::iniciar(
            self.fundo.clone(),
            enc,
            inicio..self.len.max(inicio),
            self.index.clone(),
            indexar,
            !self.rede && self.pacote.is_none(),
        );
        self.vez.ocultar(oculto);
    }

    fn guardar_comeco(&mut self) -> io::Result<()> {
        // De um pacote, o que importa é o começo do arquivo do disco, que já foi lido.
        if self.pacote.is_none() && (self.comeco.len() as u64) < COMECO.min(self.len) {
            self.comeco = ler_comeco(&*self.source, COMECO.min(self.len) as usize)?;
        }
        Ok(())
    }

    /// O arquivo veio de um compartilhamento ou de uma unidade mapeada.
    pub fn em_rede(&self) -> bool {
        self.pacote.as_ref().map_or(self.rede, |p| p.rede)
    }

    /// Prepara uma conferência, que pode ser feita sem prender quem usa o documento.
    pub fn conferencia(&self) -> Conferencia {
        if let Some(p) = &self.pacote {
            return Conferencia {
                arquivo: self.arquivo.clone(),
                fonte: p.arquivo.clone(),
                solto: None,
                len: p.len,
                comeco: self.comeco.clone(),
                dispensa: p.rede.then_some(p.len),
            };
        }
        Conferencia {
            arquivo: self.arquivo.clone(),
            fonte: self.fundo_direto.clone(),
            solto: self.solto.clone(),
            len: self.len_no_disco(),
            comeco: self.comeco.clone(),
            // Pela rede, com o arquivo parado, basta consultar o tamanho.
            dispensa: self.cache.tamanho_conhecido().filter(|_| self.rede),
        }
    }

    /// Leva em conta o que a conferência viu: o que estava guardado pode não valer mais.
    pub fn considerar(&self, c: &Conferido) {
        if self.pacote.is_some() {
            return; // a conferência viu o pacote, e não o texto
        }
        if let Some(n) = c.tamanho {
            self.cache.lembrar_tamanho(n);
        }
        if c.mudanca == Mudanca::Reescrito {
            self.cache.esvaziar();
        }
    }

    /// Confere o arquivo no disco, sem alterar o documento.
    pub fn conferir(&self) -> io::Result<Mudanca> {
        let c = self.conferencia().executar()?;
        self.considerar(&c);
        Ok(c.mudanca)
    }

    /// Passa a mostrar o que foi acrescentado; índice, filtro e busca continuam de onde pararam.
    ///
    /// Devolve `true` se o conteúdo novo mudou a codificação detectada. Nesse caso, tudo
    /// recomeça, e o filtro e a busca precisam ser definidos de novo.
    pub fn acompanhar(&mut self) -> io::Result<bool> {
        // Depois de parar, ou de um erro, só alguém faz a leitura continuar.
        let segue = |p: &Trecho| p.pedido() > 0 && p.andamento().erro.is_none();
        if self.a_passagem().is_some_and(segue) {
            self.pedir_para_o_filtro();
        }
        let atual = self.current_len()?;
        self.acompanhar_ate(atual)
    }

    /// Como `acompanhar`, sem consultar o tamanho de novo.
    pub fn acompanhar_ate(&mut self, atual: u64) -> io::Result<bool> {
        // As linhas novas ficam para quando a edição terminar.
        if atual <= self.len || self.edicao.is_some() {
            return Ok(false);
        }
        let amostra_incompleta = self.len < AMOSTRA as u64;
        self.len = atual;
        self.guardar_comeco()?;
        if amostra_incompleta {
            let amostra = self.cache.read(0, AMOSTRA)?;
            if !self.enc_fixa {
                let d = detect(&amostra);
                if let Some(p) = &mut self.pacote {
                    p.parece_texto = parece_texto(&amostra, d.encoding);
                }
                let bom = (d.bom_len > 0).then_some((d.encoding, d.bom_len));
                if d.encoding != self.enc || bom != self.bom {
                    self.bom = bom;
                    self.recomecar(d.encoding);
                    return Ok(true);
                }
            }
            // O que já foi reconhecido continua valendo: um filtro pode estar em uso.
            if self.reconhecido.data.is_none() {
                self.reconhecido = reconhecer(depois_do_bom(&amostra, self.inicio()), self.enc);
            }
        }
        let numera = self.pacote.as_ref().is_some_and(|p| p.numera);
        self.tarefas.crescer(atual, !numera);
        Ok(false)
    }

    /// Que datas e colunas as linhas deste arquivo têm.
    pub fn reconhecido(&self) -> Reconhecido {
        self.reconhecido
    }

    /// Em uma aba que não aparece, o documento usa pouca memória e cede o disco e a rede.
    pub fn ocultar(&self, sim: bool) {
        self.vez.ocultar(sim);
        if let Some(p) = self.a_passagem() {
            p.ocultar(sim);
        }
        self.cache.encolher(sim.then_some(LIMITE_DO_CACHE_OCULTO));
    }

    /// A pessoa está rolando: na rede, as varreduras param por um instante.
    pub fn dar_prioridade(&self) {
        if self.rede {
            self.vez.pausar(PAUSA_NA_REDE);
        }
    }

    /// As varreduras esperam a pessoa parar de rolar.
    pub fn pausada(&self) -> bool {
        self.vez.pausada()
    }

    /// O texto está dentro de um pacote.
    pub fn em_pacote(&self) -> bool {
        self.pacote.is_some()
    }

    #[cfg(test)]
    pub(crate) fn no_cache(&self) -> usize {
        self.cache.cached_bytes()
    }

    pub(crate) fn primeiros_bytes(&self, n: usize) -> io::Result<Vec<u8>> {
        self.cache.read(0, n)
    }

    /// Falso se o conteúdo de um pacote tem jeito de ser imagem, programa ou outro formato.
    pub fn parece_texto(&self) -> bool {
        self.pacote.as_ref().is_none_or(|p| p.parece_texto)
    }

    fn a_passagem(&self) -> Option<&Trecho> {
        self.pacote.as_ref()?.passagem.as_ref()
    }

    /// `None` se não há nada para descompactar.
    pub fn passagem(&self) -> Option<AndamentoDaPassagem> {
        Some(self.a_passagem()?.andamento())
    }

    /// Quanto o texto ocupa em um temporário, que é apagado junto com o documento.
    pub fn no_temporario(&self) -> u64 {
        match self.a_passagem() {
            Some(Trecho::Extracao(e)) => e.feito(),
            _ => 0,
        }
    }

    /// O pacote está incompleto ou danificado, e isso atinge este texto.
    pub fn dano(&self) -> Option<String> {
        let da_passagem = self.passagem().and_then(|p| p.dano);
        da_passagem.or_else(|| self.pacote.as_ref()?.dano.clone())
    }

    /// Ainda falta descompactar, ou mostrar, uma parte do texto.
    pub fn falta_texto(&self) -> bool {
        self.a_passagem()
            .is_some_and(|p| !p.andamento().terminou || p.feito() > self.len)
    }

    /// Chegou texto que `acompanhar` ainda não viu.
    pub fn texto_por_mostrar(&self) -> bool {
        self.a_passagem().is_some_and(|p| p.feito() > self.len)
    }

    /// Na rede, um pacote só é lido conforme alguém rola. Se `pos` está perto do fim do que já
    /// foi lido, pede mais um pouco e devolve `true`.
    pub fn preparar_adiante(&self, pos: u64) -> bool {
        let Some(p) = self.a_passagem().filter(|_| self.rede) else {
            return false;
        };
        let feito = p.feito();
        if p.andamento().terminou || pos + ADIANTE_NA_REDE / 2 < feito {
            return false;
        }
        p.pedir(feito + ADIANTE_NA_REDE);
        self.vez.liberar();
        true
    }

    /// Quem procura ou filtra precisa do texto inteiro.
    fn pedir_tudo(&self) {
        if let Some(p) = self.a_passagem() {
            p.pedir(u64::MAX);
        }
    }

    /// A leitura até o fim foi pedida e não foi interrompida.
    pub fn indexando(&self) -> bool {
        match self.passagem() {
            Some(p) if !p.terminou => p.andando,
            _ => self.pacote.as_ref().is_some_and(|p| p.numera) || self.tarefas.indexando(),
        }
    }

    /// Começa a indexação ou continua de onde parou.
    pub fn resume_indexing(&mut self) {
        self.vez.liberar();
        self.pedir_tudo();
        if self.pacote.as_ref().is_none_or(|p| !p.numera) {
            self.tarefas.indexar(true);
        }
    }

    /// Início do conteúdo, depois do BOM.
    fn inicio(&self) -> u64 {
        inicio_do_conteudo(self.bom, self.enc)
    }

    /// Fim do conteúdo legível: o arquivo pode ter sido truncado depois de aberto. O tamanho
    /// pode ter até 1 s, exceto logo depois de `conferir`.
    fn fim(&self) -> io::Result<u64> {
        if self.edicao.is_some() {
            return Ok(self.len);
        }
        Ok(self.len.min(self.cache.len()?))
    }

    fn indice(&self) -> RwLockReadGuard<'_, LineIndex> {
        self.index.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Todos os inícios de linha visual em `[de, ate)`, em ordem.
    fn inicios(&self, de: u64, ate: u64) -> io::Result<Vec<Inicio>> {
        let inicio = self.inicio();
        let fim = self.fim()?;
        let vazia = self.linha_vazia_no_fim()?;
        let (de, ate) = (de.max(inicio), ate.min(fim + vazia));
        if de >= ate {
            return Ok(Vec::new());
        }
        let base = de.saturating_sub(SEG + AJUSTE_MAXIMO + 1).max(inicio);
        let limite = (ate + AJUSTE_MAXIMO + 1).min(fim);
        let bytes = self.ler(base, (limite - base) as usize)?;
        let lido_ate = base + bytes.len() as u64 + vazia;
        let no_intervalo = |p: u64| p >= de && p < ate && p < lido_ate;

        let quebras: Vec<u64> = newline_ends(&bytes, base, self.enc).collect();
        let mut saida: Vec<Inicio> = quebras
            .iter()
            .copied()
            .chain((de == inicio).then_some(inicio))
            .filter(|p| no_intervalo(*p))
            .map(|pos| Inicio {
                pos,
                continuacao: false,
            })
            .collect();
        let primeiro = de.saturating_sub(AJUSTE_MAXIMO).div_ceil(SEG).max(1);
        for p in (primeiro..).map(|k| k * SEG).take_while(|p| *p < ate) {
            if p <= inicio {
                continue;
            }
            // Quebra cujo último byte está em `[p - SEG, p)`
            let i = quebras.partition_point(|q| *q <= p - SEG);
            if quebras.get(i).is_some_and(|q| *q <= p) {
                continue;
            }
            let pos = p + self.ajuste(&bytes, base, p);
            if no_intervalo(pos) {
                saida.push(Inicio {
                    pos,
                    continuacao: true,
                });
            }
        }
        // Em empate, `false` vem antes: o início após uma quebra prevalece.
        saida.sort_unstable();
        saida.dedup_by_key(|i| i.pos);
        Ok(saida)
    }

    /// Quantos bytes avançar a partir de `p` para não cortar um caractere.
    fn ajuste(&self, bytes: &[u8], base: u64, p: u64) -> u64 {
        let byte = |pos: u64| {
            let i = pos.checked_sub(base)?;
            bytes.get(usize::try_from(i).ok()?).copied()
        };
        let byte_alto = |pos: u64| match self.enc {
            TextEncoding::Utf16Le => byte(pos + 1),
            _ => byte(pos),
        };
        match self.enc {
            TextEncoding::Windows1252 => 0,
            TextEncoding::Utf8 => (0..AJUSTE_MAXIMO)
                .take_while(|i| byte(p + i).is_some_and(|b| b & 0xC0 == 0x80))
                .count() as u64,
            TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
                let antes = byte_alto(p - 2).is_some_and(|b| b & 0xFC == 0xD8);
                let depois = byte_alto(p).is_some_and(|b| b & 0xFC == 0xDC);
                if antes && depois { 2 } else { 0 }
            }
        }
    }

    /// Até `n` inícios depois de `top`, em ordem.
    fn depois(&self, top: u64, n: usize) -> io::Result<Vec<Inicio>> {
        let fim = self.fim()? + self.linha_vazia_no_fim()?;
        let mut saida = Vec::new();
        let mut de = top.saturating_add(1);
        while saida.len() < n && de < fim {
            let ate = de.saturating_add(TRECHO);
            saida.extend(self.inicios(de, ate)?);
            de = ate;
        }
        saida.truncate(n);
        Ok(saida)
    }

    /// O `n`-ésimo início antes de `pos` ou, se não houver tantos, o primeiro.
    fn antes(&self, pos: u64, n: usize) -> io::Result<u64> {
        let inicio = self.inicio();
        let mut faltam = n;
        let mut ate = pos.min(self.fim()? + self.linha_vazia_no_fim()?);
        while faltam > 0 && ate > inicio {
            let de = ate.saturating_sub(TRECHO).max(inicio);
            let achados = self.inicios(de, ate)?;
            if faltam <= achados.len() {
                return Ok(achados[achados.len() - faltam].pos);
            }
            faltam -= achados.len();
            ate = de;
        }
        Ok(inicio)
    }

    /// Até `count` linhas visuais a partir de `top`, que deve ser o início de uma delas.
    pub fn rows(&self, top: u64, count: usize) -> io::Result<Vec<Row>> {
        let fim = self.fim()?;
        let top = top.max(self.inicio());
        if top >= fim + self.linha_vazia_no_fim()? || count == 0 {
            return Ok(Vec::new());
        }
        let Some(primeiro) = self.inicios(top, top + 1)?.pop() else {
            // `top` não é um início de linha: parte da linha que o contém.
            let certo = self.snap(top)?;
            return if certo < top {
                self.rows(certo, count)
            } else {
                Ok(Vec::new())
            };
        };
        let mut inicios = vec![primeiro];
        inicios.extend(self.depois(top, count)?);
        let mut linha = self.numero_da_linha(top)?;
        let mut saida = Vec::with_capacity(inicios.len());
        for (i, este) in inicios.iter().enumerate().take(count) {
            let ate = inicios.get(i + 1).map_or(fim, |s| s.pos);
            if i > 0 && !este.continuacao {
                linha = linha.map(|l| l + 1);
            }
            let bytes = self.ler(este.pos, (ate - este.pos) as usize)?;
            saida.push(Row {
                offset: este.pos,
                line: linha,
                continuation: este.continuacao,
                text: decode_for_display(&bytes, self.enc),
            });
        }
        Ok(saida)
    }

    fn numero_da_linha(&self, pos: u64) -> io::Result<Option<u64>> {
        match &self.edicao {
            Some(e) => self.numero_no_editado(e, pos),
            None => self.numero_no_original(pos),
        }
    }

    fn numero_no_original(&self, pos: u64) -> io::Result<Option<u64>> {
        let marca = {
            let indice = self.indice();
            if pos > indice.indexed_to() {
                return Ok(None);
            }
            indice.before_offset(pos)
        };
        let mut linha = marca.line;
        self.visitar_quebras(marca.offset, pos, |_| {
            linha += 1;
            true
        })?;
        Ok(Some(linha))
    }

    /// Percorre as quebras do original entre `de` e `ate`; `visitar` devolve `false` para parar.
    fn visitar_quebras(
        &self,
        de: u64,
        ate: u64,
        mut visitar: impl FnMut(u64) -> bool,
    ) -> io::Result<()> {
        let mut pos = de;
        while pos < ate {
            let n = (ate - pos).min(BLOCO as u64);
            let bytes = self.cache.read(pos, n as usize)?;
            if bytes.is_empty() {
                break;
            }
            for q in newline_ends(&bytes, pos, self.enc) {
                if !visitar(q) {
                    return Ok(());
                }
            }
            pos += n;
        }
        Ok(())
    }

    /// Início da linha visual que contém `offset`.
    pub fn snap(&self, offset: u64) -> io::Result<u64> {
        self.antes(offset.saturating_add(1), 1)
    }

    /// Anda `rows` linhas visuais. Para na primeira e na última.
    pub fn move_by(&self, top: u64, rows: i64) -> io::Result<u64> {
        let n = usize::try_from(rows.unsigned_abs()).unwrap_or(usize::MAX);
        match rows {
            0 => Ok(top),
            1.. => Ok(self.depois(top, n)?.last().map_or(top, |i| i.pos)),
            _ => self.antes(top, n),
        }
    }

    /// Topo da tela que mostra as últimas `visible` linhas.
    pub fn end_top(&self, visible: usize) -> io::Result<u64> {
        self.antes(self.len + self.linha_vazia_no_fim()?, visible.max(1))
    }

    /// Posição da linha `line`, contada a partir de 0.
    pub fn find_line(&self, line: u64) -> io::Result<LineLookup> {
        match &self.edicao {
            Some(e) => self.achar_no_editado(e, line),
            None => self.achar_no_original(line),
        }
    }

    fn achar_no_original(&self, line: u64) -> io::Result<LineLookup> {
        let falta_texto = self.falta_texto();
        let (marca, indexado, terminado, total) = {
            let i = self.indice();
            let marca = i.before_line(line);
            let terminado = i.is_finished() && !falta_texto;
            (marca, i.indexed_to(), terminado, i.line_count())
        };
        if terminado && line >= total {
            return Ok(LineLookup::OutOfRange);
        }
        if line == 0 {
            return Ok(LineLookup::Found(marca.offset));
        }
        let mut faltam = line - marca.line;
        let mut achado = None;
        self.visitar_quebras(marca.offset, indexado, |q| {
            faltam -= 1;
            if faltam == 0 {
                achado = Some(q);
            }
            faltam > 0
        })?;
        Ok(match achado {
            Some(p) if p < self.len_no_disco() => LineLookup::Found(p),
            Some(_) if falta_texto => LineLookup::NotIndexedYet,
            Some(_) => LineLookup::OutOfRange,
            None if terminado => LineLookup::OutOfRange,
            None => LineLookup::NotIndexedYet,
        })
    }

    /// Parte já indexada, de 0.0 a 1.0.
    pub fn progress(&self) -> f32 {
        let len = self.len_no_disco();
        if len == 0 {
            return 1.0;
        }
        ((self.indice().indexed_to() as f64 / len as f64) as f32).min(1.0)
    }

    /// Linhas contadas até agora e se a contagem terminou.
    pub fn line_count(&self) -> (u64, bool) {
        if let Some(e) = &self.edicao {
            return self.contar_no_editado(e);
        }
        let falta_texto = self.falta_texto();
        let i = self.indice();
        (i.line_count(), i.is_finished() && !falta_texto)
    }

    pub fn cancel_indexing(&self) {
        if let Some(p) = self.a_passagem().filter(|p| !p.andamento().terminou) {
            p.pausar();
        }
        self.tarefas.indexar(false);
    }

    pub fn index_error(&self) -> Option<String> {
        let da_passagem = self.passagem().and_then(|p| p.erro);
        da_passagem.or_else(|| self.tarefas.erro_do_indice())
    }

    /// Quantas linhas existem até `pos`, contando uma que esteja pela metade. `None` se essa
    /// parte ainda não foi indexada.
    pub fn lines_until(&self, pos: u64) -> io::Result<Option<u64>> {
        let pos = pos.min(self.len);
        let Some(quebras) = self.numero_da_linha(pos)? else {
            return Ok(None);
        };
        let de = pos.saturating_sub(2).max(self.inicio());
        let bytes = self.ler(de, pos.saturating_sub(de) as usize)?;
        let inteira = pos <= self.inicio() || newline_ends(&bytes, de, self.enc).any(|q| q == pos);
        Ok(Some(quebras + u64::from(!inteira)))
    }

    pub fn set_filter(&self, termo: Option<Arc<Padrao>>) {
        self.filtrar(Criterios {
            textos: termo.into_iter().collect(),
            registro: None,
        });
    }

    /// Sem critérios, deixa de filtrar.
    pub fn filtrar(&self, criterios: Criterios) {
        let registro = criterios.registro.as_ref();
        let caminho = if !registro.is_some_and(|r| r.tem_periodo()) {
            Caminho::LerTudo
        } else if !self.falta_texto() {
            // O texto extraído de um `.7z` está no disco, mesmo que o pacote esteja na rede.
            let na_rede = self.rede;
            Caminho::Procurar(if na_rede { PONTOS_NA_REDE } else { PONTOS })
        } else if self.rede && registro.is_some_and(|r| r.ate.is_some()) {
            Caminho::PararNoFim
        } else {
            Caminho::LerTudo
        };
        if !criterios.vazios() && caminho != Caminho::PararNoFim {
            self.pedir_tudo();
        }
        self.esquecer_salto();
        self.vez.liberar();
        self.tarefas_do_texto().filtrar(criterios, caminho);
        self.pedir_para_o_filtro();
    }

    /// Lê também a parte do arquivo que o período dispensou.
    pub fn examinar_tudo(&self) {
        self.pedir_tudo();
        self.esquecer_salto();
        self.vez.liberar();
        self.tarefas_do_texto().examinar_tudo();
    }

    /// Um filtro que para depois do período só pede o texto aos poucos.
    fn pedir_para_o_filtro(&self) {
        if let Some(p) = self.a_passagem()
            && let Some(examinado) = self.tarefas.falta_para_o_filtro()
        {
            p.pedir(examinado + ADIANTE_NO_FILTRO);
        }
    }

    pub fn filter_status(&self) -> Option<Andamento> {
        self.ativas().filtro().map(|a| self.ate_aqui(a))
    }

    /// A data da linha em `offset` ou da mais próxima antes dela; se não houver, da próxima.
    pub fn data_em(&self, offset: u64) -> io::Result<Option<i64>> {
        let offset = offset.clamp(self.inicio(), self.fim()?.max(self.inicio()));
        self.com_datas(|v, r| {
            let dela = data_a_partir(v, r, offset, offset + 1)?;
            if let Some((_, d)) = dela {
                return Ok(Some(d.instante));
            }
            let antes = v.ultima_linha_com(offset, |l| data_da_linha(v, r, l))?;
            if let Some((_, t)) = antes {
                return Ok(Some(t));
            }
            Ok(data_a_partir(v, r, offset, u64::MAX)?.map(|(_, d)| d.instante))
        })
    }

    /// O cabeçalho da linha em `offset` ou, se ela não tem, o do registro de que ela faz parte.
    pub fn cabecalho_em(&self, offset: u64) -> io::Result<Option<Cabecalho>> {
        self.com_datas(|v, r| {
            let ler = |linha: &[u8]| {
                let comeco = Comeco::novo(linha, v.enc);
                let (data, fim) = comeco.data(r.formato)?;
                let campos = comeco.colunas(fim).map(|c| {
                    [c.pid, c.thread, c.sessao].map(|t| String::from_utf8_lossy(t).into_owned())
                });
                Some(Cabecalho {
                    instante: data.instante,
                    campos,
                })
            };
            if data_a_partir(v, r, offset, offset.saturating_add(1))?.is_some() {
                let mut buf = Vec::new();
                v.completar(&mut buf, offset, 4 << 10)?;
                let fim = newline_ends(&buf, 0, v.enc).next();
                let linha = &buf[..fim.map_or(buf.len(), |f| f as usize)];
                return Ok(ler(sem_quebra(linha, v.enc)));
            }
            Ok(v.ultima_linha_com(offset, ler)?.map(|(_, c)| c))
        })
    }

    /// A primeira data do arquivo e a última do que já é conhecido.
    pub fn datas_extremas(&self) -> io::Result<Option<(i64, i64)>> {
        self.com_datas(|v, r| {
            let primeira = data_a_partir(v, r, v.conteudo.start, u64::MAX)?;
            let ultima = v.ultima_linha_com(v.conteudo.end, |l| data_da_linha(v, r, l))?;
            Ok(primeira.map(|(_, d)| d.instante).zip(ultima.map(|u| u.1)))
        })
    }

    /// `None` se não há datas conhecidas neste arquivo.
    fn com_datas<T>(
        &self,
        f: impl FnOnce(&Varredura, &Registro) -> io::Result<Option<T>>,
    ) -> io::Result<Option<T>> {
        let Some(formato) = self.reconhecido.data else {
            return Ok(None);
        };
        let registro = Registro {
            formato,
            de: None,
            ate: None,
            campos: Default::default(),
        };
        let inicio = self.inicio();
        let v = Varredura {
            fonte: self.fonte_da_tela(),
            enc: self.enc,
            padroes: &[],
            registro: Some(&registro),
            pulos: &[],
            datas_de: 0,
            conteudo: inicio..self.fim()?.max(inicio),
        };
        f(&v, &registro)
    }

    /// O fim do que já foi descompactado ainda não é o fim do texto.
    fn ate_aqui(&self, a: Andamento) -> Andamento {
        // O que ainda chegar vem depois do período e não será lido.
        if a.leitura == Leitura::SoOPeriodo && self.tarefas.parou_no_fim() {
            return Andamento {
                progresso: 1.0,
                terminou: true,
                ..a
            };
        }
        match self.passagem() {
            Some(p) if self.falta_texto() => Andamento {
                progresso: a.progresso * p.progresso,
                terminou: false,
                ..a
            },
            _ => a,
        }
    }

    /// A busca só considera as linhas que passam no filtro.
    pub fn set_search(&self, termo: Option<Arc<Padrao>>) {
        if termo.is_some() {
            self.pedir_tudo();
        }
        self.esquecer_salto();
        self.vez.liberar();
        self.lembrar_busca(&termo);
        self.tarefas_do_texto().definir_busca(termo);
    }

    pub fn search_status(&self) -> Option<Andamento> {
        self.ativas().busca().map(|a| self.ate_aqui(a))
    }

    /// Pede a próxima linha encontrada a partir de `de`, ou a anterior a `de`.
    pub fn jump(&self, de: u64, sentido: Sentido) {
        self.vez.liberar();
        self.esquecer_salto();
        if let Some(p) = self.pacote.as_ref().filter(|_| self.falta_texto()) {
            // O texto que falta também conta: dar a volta agora pularia essa parte.
            self.pedir_tudo();
            *travar(&p.salto) = Some(SaltoPendente {
                de,
                sentido,
                parou_com: None,
            });
            self.tarefas.saltar_sem_volta(de, sentido);
        } else {
            self.tarefas_do_texto().saltar(de, sentido);
        }
    }

    fn esquecer_salto(&self) {
        if let Some(p) = &self.pacote {
            *travar(&p.salto) = None;
        }
    }

    pub fn jump_pending(&self) -> bool {
        let espera = |p: &DentroDeUmPacote| travar(&p.salto).is_some();
        (self.ativas().saltando() && !self.busca_antiga())
            || self.pacote.as_ref().is_some_and(espera)
    }

    /// Entrega o resultado do último pedido uma única vez.
    pub fn jump_result(&self) -> Option<Salto> {
        // Depois de uma mudança no texto, a posição achada pode ser a de outra linha.
        let resultado = self.ativas().resultado_do_salto();
        let resultado = resultado.filter(|_| !self.busca_antiga());
        let Some(p) = &self.pacote else {
            return resultado;
        };
        let mut guarda = travar(&p.salto);
        let Some(s) = &mut *guarda else {
            return resultado;
        };
        match resultado {
            Some(Salto::NaoAchou) => {
                if s.sentido == Sentido::Proxima {
                    s.de = self.tarefas.parou_em().max(s.de);
                }
                s.parou_com = Some(self.len);
            }
            Some(_) => {
                *guarda = None;
                return resultado;
            }
            None => {}
        }
        let parou_com = s.parou_com?;
        let (de, sentido) = (s.de, s.sentido);
        if !self.falta_texto() {
            *guarda = None;
            self.tarefas.saltar(de, sentido);
        } else if sentido == Sentido::Proxima && self.len > parou_com {
            s.parou_com = None;
            self.tarefas.saltar_sem_volta(de, sentido);
        }
        None
    }

    /// Linhas filtradas `[primeira, primeira + n)`. De uma linha longa, só o começo.
    pub fn filtered_rows(&self, primeira: u64, n: usize) -> io::Result<Vec<Row>> {
        let posicoes = self.no_filtro(|v, a| contagem::posicoes(v, &a.contagem, primeira, n))?;
        let mut saida = Vec::new();
        for p in posicoes.unwrap_or_default() {
            saida.extend(self.rows(p, 1)?);
        }
        Ok(saida)
    }

    /// Número da primeira linha filtrada em `offset` ou depois. `None` se não há filtro ou se
    /// ele ainda não chegou lá.
    pub fn filtered_at(&self, offset: u64) -> io::Result<Option<u64>> {
        let offset = offset.min(self.fim()?);
        let numero = self.no_filtro(|v, a| contagem::numero_em(v, &a.contagem, offset))?;
        Ok(numero.flatten())
    }

    /// Começa a ler o trecho em outra thread. Só vale o último pedido.
    pub fn copiar(&mut self, faixa: Faixa) {
        self.copiar_ate(faixa, copia::LIMITE);
    }

    pub(crate) fn copiar_ate(&mut self, mut faixa: Faixa, limite: usize) {
        self.copia = None;
        self.vez.liberar();
        let inicio = self.inicio();
        let filtro = self.ativas().alvo_do_filtro().map(|a| copia::Filtro {
            filtragem: a.filtragem,
            contagem: a.contagem,
        });
        let (fonte, da_tela) = self.fontes_da_copia(&mut faixa);
        self.copia = Some(Copia::iniciar(copia::Pedido {
            fonte,
            da_tela,
            enc: self.enc,
            conteudo: inicio..self.len.max(inicio),
            filtro,
            faixa,
            limite,
        }));
    }

    /// Começa a gravar em `destino` as linhas do filtro. Continua mesmo sem o documento.
    ///
    /// `ao_vivo` deixa de fora uma última linha que ainda não terminou.
    pub fn extrair(&self, destino: Destino, ao_vivo: bool) -> Result<Extrato, String> {
        let livre = Arc::new(crate::pacote::temporario::espaco_livre);
        self.extrair_para(destino, ao_vivo, livre)
    }

    pub(crate) fn extrair_para(
        &self,
        destino: Destino,
        ao_vivo: bool,
        livre: EspacoLivre,
    ) -> Result<Extrato, String> {
        if self.edicao().is_some_and(|e| e.modificado) {
            return Err("Salve as alterações antes de extrair.".into());
        }
        let Some((alvo, contagem)) = self.ativas().retrato() else {
            return Err("Não há nenhum filtro em uso.".into());
        };
        let segura = self
            .segurar()
            .map_err(|e| format!("Não foi possível ler o arquivo: {e}"))?;
        self.vez.liberar();
        let inicio = self.inicio();
        let texto = self.a_passagem().cloned();
        let fonte = texto.as_ref().and_then(Trecho::mais_um_leitor);
        let fonte = fonte.unwrap_or_else(|| self.fundo.clone());
        Ok(Extrato::iniciar(
            extrair::Pedido {
                fonte,
                enc: self.enc,
                conteudo: inicio..self.len.max(inicio),
                texto,
                alvo,
                contagem,
                conferencia: self.conferencia().do_aberto(),
                _aberto: self.aberto.clone(),
                _segura: segura,
                dano: self.dano(),
                ao_vivo,
            },
            destino,
            livre,
        ))
    }

    /// O arquivo aberto está na rede, mesmo que o texto já tenha sido descompactado aqui.
    pub fn origem_na_rede(&self) -> bool {
        self.pacote.as_ref().map_or(self.rede, |p| p.rede)
    }

    /// Quanto uma extração leria pela rede; `None` se o texto está neste computador.
    pub fn leria_da_rede(&self) -> Option<u64> {
        if let Some(p) = self.pacote.as_ref().filter(|p| p.passagem.is_some()) {
            // Mesmo o texto que já foi lido precisa ser descompactado de novo.
            let falta = !matches!(&p.passagem, Some(Trecho::Extracao(_))) || self.falta_texto();
            return (p.rede && falta).then_some(p.len);
        }
        let (alvo, contagem) = self.ativas().retrato().filter(|_| self.rede)?;
        Some(extrair::a_ler(&alvo, &contagem, self.inicio()..self.len))
    }

    /// De 0.0 a 1.0; `None` se não há cópia em andamento.
    pub fn copiando(&self) -> Option<f32> {
        self.copia.as_ref().map(Copia::progresso)
    }

    pub fn cancelar_copia(&self) {
        if let Some(c) = &self.copia {
            c.cancelar();
        }
    }

    /// Entrega o resultado da cópia uma única vez.
    pub fn copiado(&mut self) -> Option<Copiado> {
        let r = self.copia.as_ref()?.resultado()?;
        self.copia = None;
        Some(r)
    }

    fn no_filtro<T>(
        &self,
        f: impl FnOnce(&Varredura, &Alvo) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        let Some(alvo) = self.ativas().alvo_do_filtro() else {
            return Ok(None);
        };
        let inicio = self.inicio();
        let conteudo = inicio..self.fim()?.max(inicio);
        let filtragem = &alvo.filtragem;
        let r = filtragem.varrer(self.fonte_da_tela(), self.enc, conteudo, 0, |v| f(v, &alvo));
        r.map(Some)
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        self.vez.encerrar();
    }
}

fn depois_do_bom(amostra: &[u8], inicio: u64) -> &[u8] {
    amostra.get(inicio as usize..).unwrap_or_default()
}

fn data_da_linha(v: &Varredura, r: &Registro, linha: &[u8]) -> Option<i64> {
    let (data, _) = Comeco::novo(linha, v.enc).data(r.formato)?;
    Some(data.instante)
}

/// O que abrir de um pacote.
pub(crate) enum Dentro {
    /// Sem compressão: os bytes estão nesta faixa do arquivo.
    Inteiro(Range<u64>),
    /// O texto que sai da descompactação ou uma faixa dele.
    Compactado(Arc<Descompactacao>, Option<Range<u64>>),
    /// O texto que está indo para um temporário.
    Extraido(Extracao),
}

/// Um texto quase não tem caracteres de controle.
fn parece_texto(amostra: &[u8], enc: TextEncoding) -> bool {
    let controle = |b: &&u8| **b < 0x20 && !matches!(**b, b'\t' | b'\n' | b'\r' | 0x0C | 0x1B);
    enc.is_utf16() || amostra.iter().filter(controle).count() * 50 <= amostra.len()
}

/// O BOM só é pulado se for da codificação em uso.
fn inicio_do_conteudo(bom: Option<(TextEncoding, u64)>, enc: TextEncoding) -> u64 {
    match bom {
        Some((e, n)) if e == enc => n,
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Inicio {
    pos: u64,
    continuacao: bool,
}

#[cfg(test)]
#[path = "document/periodo.rs"]
mod testes_do_periodo;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consulta::Consulta;
    use crate::source::MemSource;
    use crate::tarefas::testes::Porteira;
    use proptest::prelude::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn doc(b: &[u8]) -> Document {
        Document::from_source(Arc::new(MemSource(b.to_vec())), None).unwrap()
    }
    fn textos(d: &Document, top: u64, n: usize) -> Vec<String> {
        d.rows(top, n)
            .unwrap()
            .into_iter()
            .map(|r| r.text)
            .collect()
    }
    fn esperar_indice(d: &Document) {
        let t = Instant::now();
        while !d.line_count().1 {
            assert!(t.elapsed() < Duration::from_secs(10), "demorou demais");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn navega() {
        let d = doc(b"um\r\ndois\ntres\n");
        assert_eq!(textos(&d, 0, 10), ["um", "dois", "tres"]);
        assert_eq!(d.snap(6).unwrap(), 4);
        assert_eq!(d.move_by(0, 2).unwrap(), 9);
        assert_eq!(d.move_by(9, -5).unwrap(), 0);
        assert_eq!(textos(&d, d.end_top(2).unwrap(), 2), ["dois", "tres"]);
    }

    #[test]
    fn oculto_guarda_pouco_e_continua_trabalhando() {
        let linhas: String = (0..400_000).map(|i| format!("linha {i}\n")).collect();
        let mut d = doc(linhas.as_bytes());
        let ler_tudo = |d: &Document| {
            for pos in (0..d.len()).step_by(BLOCO) {
                d.rows(pos, 1).unwrap();
            }
        };
        ler_tudo(&d);
        assert!(d.no_cache() > LIMITE_DO_CACHE_OCULTO);
        d.ocultar(true);
        assert_eq!(d.no_cache(), LIMITE_DO_CACHE_OCULTO);
        // Trocar a codificação recomeça as varreduras, que continuam ocultas.
        d.set_encoding(TextEncoding::Windows1252);
        d.set_filter(Some(termo("9999", TextEncoding::Windows1252)));
        ler_tudo(&d);
        assert_eq!(d.no_cache(), LIMITE_DO_CACHE_OCULTO);
        esperar_indice(&d);
        esperar_filtro(&d);
        assert_eq!(d.filter_status().unwrap().total, 76);
        d.ocultar(false);
        ler_tudo(&d);
        assert!(d.no_cache() > LIMITE_DO_CACHE_OCULTO);
    }

    /// Demora a responder e anota quando foi lida.
    struct RedeLenta(MemSource, std::sync::Mutex<Vec<Instant>>);
    impl ByteSource for RedeLenta {
        fn len(&self) -> io::Result<u64> {
            self.0.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            std::thread::sleep(Duration::from_millis(5));
            travar(&self.1).push(Instant::now());
            self.0.read_at(offset, buf)
        }
    }

    #[test]
    fn na_rede_o_oculto_espera_o_visivel() {
        let abrir = || {
            let texto = "uma linha qualquer\n".repeat(400_000).into_bytes();
            let fonte = Arc::new(RedeLenta(MemSource(texto), Default::default()));
            let d = Document::da_rede(fonte.clone(), fonte.clone(), None).unwrap();
            (fonte, d)
        };
        let ((fonte_visivel, visivel), (fonte_oculta, oculto)) = (abrir(), abrir());
        oculto.ocultar(true);
        let lidas = travar(&fonte_visivel.1).len();
        visivel.set_filter(Some(termo("nada", visivel.encoding())));
        while travar(&fonte_visivel.1).len() == lidas {
            std::thread::sleep(Duration::from_millis(1));
        }
        let antes = travar(&fonte_oculta.1).len();
        oculto.set_filter(Some(termo("nada", oculto.encoding())));
        esperar_filtro(&visivel);
        let fim = *travar(&fonte_visivel.1).last().unwrap();
        esperar_filtro(&oculto);
        let lidas = travar(&fonte_oculta.1);
        assert!(lidas.len() > antes && lidas[antes..].iter().all(|t| *t > fim));
    }

    #[test]
    fn vazio_nao_quebra() {
        let d = doc(b"");
        assert!(d.rows(0, 10).unwrap().is_empty());
        assert_eq!(d.end_top(10).unwrap(), 0);
        assert_eq!(d.move_by(0, 5).unwrap(), 0);
        assert_eq!(d.move_by(0, -5).unwrap(), 0);
        assert_eq!(d.snap(7).unwrap(), 0);
        esperar_indice(&d);
        assert_eq!(d.find_line(0).unwrap(), LineLookup::OutOfRange);
        assert_eq!(d.progress(), 1.0);
    }

    #[test]
    fn linha_gigante_e_acentos_na_divisa() {
        // O "x" desloca os acentos, para que a divisa caia no meio de um deles
        for prefixo in ["", "x"] {
            let d = doc(format!("{prefixo}{}", "ç".repeat(3 << 20)).as_bytes());
            let rows = d.rows(0, 50).unwrap();
            assert_eq!(rows.len(), 50);
            assert!(!rows[0].continuation);
            assert!(rows[1].continuation);
            assert!(
                rows.iter()
                    .all(|r| r.text.len() <= 33 * 1024 && !r.text.contains('\u{FFFD}'))
            );
        }
    }

    #[test]
    fn par_substituto_utf16_na_divisa() {
        let mut b = b"\xFF\xFE".to_vec();
        b.extend(
            "😀"
                .repeat(20_000)
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let d = doc(&b);
        assert_eq!(d.encoding(), TextEncoding::Utf16Le);
        let rows = d.rows(2, 10).unwrap();
        assert!(rows.len() > 1);
        assert!(rows.iter().all(|r| !r.text.contains('\u{FFFD}')));
        assert_eq!(
            rows.iter().map(|r| r.text.chars().count()).sum::<usize>(),
            20_000
        );
    }

    #[test]
    fn numera_as_linhas_e_nao_as_continuacoes() {
        let d = doc(format!("a\n{}\nb\n", "x".repeat(40_000)).as_bytes());
        esperar_indice(&d);
        let rows = d.rows(0, 10).unwrap();
        let linhas: Vec<_> = rows.iter().map(|r| (r.line, r.continuation)).collect();
        assert_eq!(
            linhas,
            [
                (Some(0), false),
                (Some(1), false),
                (Some(1), true),
                (Some(2), false)
            ]
        );
        // O mesmo resultado começando no meio
        let meio = d.rows(rows[2].offset, 10).unwrap();
        assert_eq!((meio[0].line, meio[0].continuation), (Some(1), true));
        assert_eq!(meio[1].line, Some(2));
    }

    #[test]
    fn bom_nao_aparece() {
        let d = doc(b"\xEF\xBB\xBFum\ndois");
        assert_eq!(d.end_top(10).unwrap(), 3);
        assert_eq!(textos(&d, 3, 10), ["um", "dois"]);
        assert_eq!(d.move_by(6, -9).unwrap(), 3);
        assert_eq!(d.snap(0).unwrap(), 3);
    }

    #[test]
    fn linha_por_numero() {
        let t: String = (0..5000).map(|i| format!("linha {i}\n")).collect();
        let d = doc(t.as_bytes());
        esperar_indice(&d);
        let LineLookup::Found(p) = d.find_line(4321).unwrap() else {
            panic!("não achou");
        };
        assert_eq!(textos(&d, p, 1), ["linha 4321"]);
        assert_eq!(d.rows(p, 1).unwrap()[0].line, Some(4321));
        assert_eq!(d.find_line(0).unwrap(), LineLookup::Found(0));
        assert_eq!(d.find_line(5000).unwrap(), LineLookup::OutOfRange);
        assert_eq!(d.line_count(), (5000, true));
    }

    #[test]
    fn trocar_a_codificacao_refaz_o_indice() {
        let mut d = doc(b"a\xE7\xE3o\nfim\n");
        assert_eq!(d.encoding(), TextEncoding::Windows1252);
        assert_eq!(textos(&d, 0, 1), ["ação"]);
        d.set_encoding(TextEncoding::Utf8);
        assert_eq!(textos(&d, 0, 1), ["a\u{FFFD}\u{FFFD}o"]);
        esperar_indice(&d);
        assert_eq!(d.line_count(), (2, true));
    }

    /// Linhas de 100 bytes, com 10 ms de espera por leitura.
    struct Lenta(u64);
    impl ByteSource for Lenta {
        fn len(&self) -> io::Result<u64> {
            Ok(self.0)
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            std::thread::sleep(Duration::from_millis(10));
            let n = buf.len().min((self.0 - offset.min(self.0)) as usize);
            for (i, b) in buf[..n].iter_mut().enumerate() {
                let fim_de_linha = (offset + i as u64) % 100 == 99;
                *b = if fim_de_linha { b'\n' } else { b'x' };
            }
            Ok(n)
        }
    }

    #[test]
    fn fim_antes_do_indice() {
        let tamanho = 1_000_000_000;
        let d = Document::from_source(Arc::new(Lenta(tamanho)), None).unwrap();
        let t = Instant::now();
        let topo = d.end_top(50).unwrap();
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(topo, tamanho - 50 * 100);
        let rows = d.rows(topo, 60).unwrap();
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0].line, None);
        assert_eq!(
            d.find_line(tamanho / 100 - 1).unwrap(),
            LineLookup::NotIndexedYet
        );
    }

    #[test]
    fn parar_e_continuar_a_indexacao() {
        let tamanho = 50_000_000;
        let fundo = Porteira::nova(tamanho);
        let tela = Arc::new(Lenta(tamanho));
        let mut d = Document::de_fontes(tela, fundo.clone(), None, false).unwrap();
        fundo.chegada(1);
        d.cancel_indexing();
        fundo.liberar(usize::MAX);
        let t = Instant::now();
        while d.progress() == 0.0 {
            assert!(t.elapsed() < Duration::from_secs(10));
        }
        assert!(d.tarefas.sem_trabalho());
        assert!(d.progress() < 0.1 && !d.line_count().1);
        d.resume_indexing();
        esperar_indice(&d);
        assert_eq!(d.line_count(), (tamanho / 100, true));
    }

    fn termo(t: &str, enc: TextEncoding) -> Arc<Padrao> {
        let c = Consulta {
            texto: t.into(),
            ..Default::default()
        };
        Arc::new(Padrao::novo(&c, enc).unwrap())
    }

    fn esperar_filtro(d: &Document) {
        let t = Instant::now();
        while !d.filter_status().unwrap().terminou {
            assert!(t.elapsed() < Duration::from_secs(10), "demorou demais");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn linhas_filtradas_com_numero_original() {
        let t: String = (0..5000).map(|i| format!("linha {i}\n")).collect();
        let d = doc(t.as_bytes());
        d.set_filter(Some(termo("99", d.encoding())));
        esperar_filtro(&d);
        esperar_indice(&d);
        let rows = d.filtered_rows(1, 3).unwrap();
        let ver: Vec<_> = rows.iter().map(|r| (&*r.text, r.line)).collect();
        assert_eq!(
            ver,
            [
                ("linha 199", Some(199)),
                ("linha 299", Some(299)),
                ("linha 399", Some(399))
            ]
        );
        assert_eq!(d.filtered_at(rows[1].offset).unwrap(), Some(2));
        assert_eq!(d.filtered_at(rows[1].offset + 1).unwrap(), Some(3));
        d.set_filter(None);
        assert!(d.filter_status().is_none());
        assert!(d.filtered_rows(0, 9).unwrap().is_empty());
    }

    #[test]
    fn linha_gigante_filtrada_mostra_so_o_comeco() {
        let d = doc(format!("a\nERRO {}\nb\n", "x".repeat(8 << 20)).as_bytes());
        d.set_filter(Some(termo("erro", d.encoding())));
        esperar_filtro(&d);
        let rows = d.filtered_rows(0, 9).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].text.starts_with("ERRO x") && rows[0].text.len() <= 33 * 1024);
    }

    #[test]
    fn linhas_novas_aparecem() {
        let mut arq = tempfile::NamedTempFile::new().unwrap();
        write!(arq, "um\ndo").unwrap();
        let mut d = Document::open(arq.path()).unwrap();
        esperar_indice(&d);
        assert_eq!(d.lines_until(5).unwrap(), Some(2));
        write!(arq, "is\ntres\n").unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Cresceu { de: 5, para: 13 });
        // Sem acompanhar, nada muda
        assert_eq!(textos(&d, 0, 9), ["um", "do"]);
        d.acompanhar().unwrap();
        assert_eq!(textos(&d, 0, 9), ["um", "dois", "tres"]);
        esperar_indice(&d);
        assert_eq!(d.line_count(), (3, true));
        assert_eq!(d.lines_until(5).unwrap(), Some(2));
        assert_eq!(d.lines_until(13).unwrap(), Some(3));
        assert_eq!(d.conferir().unwrap(), Mudanca::Nenhuma);
    }

    #[test]
    fn arquivo_vazio_que_recebe_conteudo() {
        let mut arq = tempfile::NamedTempFile::new().unwrap();
        let mut d = Document::open(arq.path()).unwrap();
        let utf16: Vec<u8> = "\u{FEFF}ação\nfim\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        // Primeiro chega só metade do BOM
        arq.write_all(&utf16[..1]).unwrap();
        d.acompanhar().unwrap();
        arq.write_all(&utf16[1..]).unwrap();
        assert!(d.acompanhar().unwrap(), "a codificação mudou");
        assert_eq!(d.encoding(), TextEncoding::Utf16Le);
        let topo = d.snap(0).unwrap();
        assert_eq!(textos(&d, topo, 9), ["ação", "fim"]);
    }

    #[test]
    fn codificacao_escolhida_nao_muda_sozinha() {
        let mut arq = tempfile::NamedTempFile::new().unwrap();
        writeln!(arq, "abc").unwrap();
        let mut d = Document::open(arq.path()).unwrap();
        d.set_encoding(TextEncoding::Utf8);
        arq.write_all(b"a\xE7\xE3o\n").unwrap();
        assert!(!d.acompanhar().unwrap());
        assert_eq!(d.encoding(), TextEncoding::Utf8);
        // Na detecção automática, o acento revela a codificação
        let mut arq = tempfile::NamedTempFile::new().unwrap();
        writeln!(arq, "abc").unwrap();
        let mut d = Document::open(arq.path()).unwrap();
        arq.write_all(b"a\xE7\xE3o\n").unwrap();
        assert!(d.acompanhar().unwrap());
        assert_eq!(textos(&d, 0, 9), ["abc", "ação"]);
    }

    #[test]
    fn rotacao_e_percebida() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.log");
        std::fs::write(&p, "antigo\n").unwrap();
        let d = Document::open(&p).unwrap();
        std::fs::rename(&p, dir.path().join("a.log.1")).unwrap();
        // Enquanto o novo não existe, não há o que abrir
        assert_eq!(d.conferir().unwrap(), Mudanca::Nenhuma);
        std::fs::write(&p, "novo, maior que o antigo\n").unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Substituido);
        assert_eq!(textos(&d, 0, 9), ["antigo"]);
    }

    #[test]
    fn reescrito_maior_e_percebido() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.log");
        std::fs::write(&p, "antigo\n").unwrap();
        let d = Document::open(&p).unwrap();
        std::fs::write(&p, "conteudo novo e maior\n").unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Reescrito);
        std::fs::write(&p, "x").unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Encolheu);
    }

    #[test]
    fn truncado_enquanto_aberto() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.log");
        std::fs::write(&p, "linha\n".repeat(200_000)).unwrap();
        let d = Document::open(&p).unwrap();
        let topo = d.end_top(10).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(0)
            .unwrap();
        // Até a próxima conferência, o fim guardado ainda pode aparecer.
        d.rows(topo, 10).unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Encolheu);
        assert!(d.rows(topo, 10).unwrap().is_empty());
        assert!(d.rows(0, 10).unwrap().is_empty());
        d.move_by(topo, 5).unwrap();
        d.move_by(topo, -5).unwrap();
        d.end_top(10).unwrap();
        d.find_line(100).unwrap();
    }

    /// Conta as leituras e as consultas de tamanho.
    #[derive(Default)]
    struct Contadora {
        dados: Vec<u8>,
        leituras: AtomicUsize,
        tamanhos: AtomicUsize,
    }
    impl Contadora {
        fn nova(dados: Vec<u8>) -> Arc<Self> {
            Arc::new(Self {
                dados,
                ..Default::default()
            })
        }
        fn contas(&self) -> (usize, usize) {
            let ver = |c: &AtomicUsize| c.load(Ordering::Relaxed);
            (ver(&self.leituras), ver(&self.tamanhos))
        }
    }
    impl ByteSource for Contadora {
        fn len(&self) -> io::Result<u64> {
            self.tamanhos.fetch_add(1, Ordering::Relaxed);
            Ok(self.dados.len() as u64)
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.leituras.fetch_add(1, Ordering::Relaxed);
            let resto = self.dados.get(offset as usize..).unwrap_or_default();
            let n = resto.len().min(buf.len());
            buf[..n].copy_from_slice(&resto[..n]);
            Ok(n)
        }
    }

    #[test]
    fn rolar_no_fim_nao_volta_ao_disco() {
        // O último bloco fica pela metade.
        let fonte = Contadora::nova("uma linha qualquer\n".repeat(20_000).into_bytes());
        let mut d = Document::from_source(fonte.clone(), None).unwrap();
        Arc::get_mut(&mut d.cache).unwrap().nao_vencer();
        esperar_indice(&d);
        let topo = d.end_top(40).unwrap();
        d.rows(topo, 40).unwrap();
        let antes = fonte.contas();
        let acima = d.move_by(topo, -3).unwrap();
        assert_eq!(d.rows(acima, 40).unwrap().len(), 40);
        assert_eq!(d.end_top(40).unwrap(), topo);
        assert_eq!(fonte.contas(), antes);
    }

    #[test]
    fn o_fim_guardado_nao_esconde_mudancas() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.log");
        std::fs::write(&p, "um\ndois\n").unwrap();
        let mut d = Document::open(&p).unwrap();
        Arc::get_mut(&mut d.cache).unwrap().nao_vencer();
        assert_eq!(textos(&d, 0, 10), ["um", "dois"]);

        let mut f = std::fs::File::options().append(true).open(&p).unwrap();
        f.write_all(b"tres\n").unwrap();
        assert!(matches!(d.conferir().unwrap(), Mudanca::Cresceu { .. }));
        d.acompanhar().unwrap();
        assert_eq!(textos(&d, 0, 10), ["um", "dois", "tres"]);

        // Mesmo tamanho, outro conteúdo
        std::fs::write(&p, "UM\nDOIS\nTRES\n").unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Reescrito);
        assert_eq!(textos(&d, 0, 10), ["UM", "DOIS", "TRES"]);

        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(3)
            .unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Encolheu);
        assert_eq!(textos(&d, 0, 10), ["UM"]);
    }

    #[test]
    fn tela_e_varreduras_usam_acessos_separados() {
        let texto = "uma linha qualquer\n".repeat(200_000).into_bytes();
        let (tela, fundo) = (Contadora::nova(texto.clone()), Contadora::nova(texto));
        let d = Document::com_fontes(tela.clone(), fundo.clone(), None).unwrap();
        esperar_indice(&d);
        d.set_filter(Some(termo("nada", d.encoding())));
        esperar_filtro(&d);
        let (antes_tela, antes_fundo) = (tela.contas().0, fundo.contas().0);
        assert!(antes_tela <= 3, "a varredura leu pela tela: {antes_tela}");
        assert!(antes_fundo > 0);
        d.rows(d.snap(1_000_000).unwrap(), 40).unwrap();
        assert!(tela.contas().0 > antes_tela);
        assert_eq!(fundo.contas().0, antes_fundo);
    }

    #[test]
    fn depois_da_troca_os_dois_acessos_leem_o_antigo() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.log");
        std::fs::write(&p, "antigo\n".repeat(50_000)).unwrap();
        let mut d = Document::open(&p).unwrap();
        std::fs::rename(&p, dir.path().join("a.log.1")).unwrap();
        std::fs::write(&p, "novo\n").unwrap();
        d.set_encoding(TextEncoding::Utf8); // refaz o índice desde o início
        esperar_indice(&d);
        assert_eq!(d.line_count(), (50_000, true));
        d.set_filter(Some(termo("antigo", d.encoding())));
        esperar_filtro(&d);
        assert_eq!(d.filter_status().unwrap().total, 50_000);
        assert_eq!(textos(&d, 0, 1), ["antigo"]);
    }

    #[test]
    fn na_rede_so_le_o_que_a_tela_pede() {
        let texto = "uma linha qualquer\n".repeat(200_000).into_bytes();
        let (tela, fundo) = (Contadora::nova(texto.clone()), Contadora::nova(texto));
        let mut d = Document::da_rede(tela.clone(), fundo.clone(), None).unwrap();
        // Rolar, saltar e ir ao fim não dependem da numeração.
        let topo = d.end_top(40).unwrap();
        let linhas = d.rows(topo, 40).unwrap();
        assert_eq!((linhas.len(), linhas[0].line), (40, None));
        d.rows(d.snap(1_000_000).unwrap(), 40).unwrap();
        let antes = tela.contas();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(d.conferir().unwrap(), Mudanca::Nenhuma);
        assert_eq!(fundo.contas(), (0, 1), "só uma consulta de tamanho");
        assert_eq!(tela.contas(), antes);
        assert_eq!(d.line_count(), (0, false));

        // Trocar a codificação não começa a numeração.
        d.set_encoding(TextEncoding::Windows1252);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fundo.contas().0, 0);
        d.resume_indexing();
        esperar_indice(&d);
        assert_eq!(d.line_count(), (200_000, true));
    }

    #[test]
    fn na_rede_rolar_pausa_a_numeracao() {
        let texto = "uma linha qualquer\n".repeat(200_000).into_bytes();
        let fundo = Contadora::nova(texto.clone());
        let mut d = Document::da_rede(Contadora::nova(texto), fundo.clone(), None).unwrap();
        d.resume_indexing();
        d.vez.pausar(Duration::from_secs(3600));
        std::thread::sleep(Duration::from_millis(50));
        let antes = fundo.contas().0;
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(fundo.contas().0, antes);
        assert!(!d.line_count().1);
        // Um filtro pedido durante a pausa começa na hora.
        d.set_filter(Some(termo("nada", d.encoding())));
        esperar_filtro(&d);
        // Descartar o documento não espera a pausa acabar.
        d.vez.pausar(Duration::from_secs(3600));
        drop(d);
    }

    #[test]
    fn na_rede_percebe_mudancas_do_arquivo() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.log");
        std::fs::write(&p, "um\n").unwrap();
        let mut d = Document::open_como(&p, true).unwrap();
        assert!(d.em_rede() && !d.indexando());
        let mut f = std::fs::File::options().append(true).open(&p).unwrap();
        f.write_all(b"dois\n").unwrap();
        let c = d.conferencia().executar().unwrap();
        d.considerar(&c);
        let Mudanca::Cresceu { para, .. } = c.mudanca else {
            panic!("{c:?}");
        };
        d.acompanhar_ate(para).unwrap();
        assert_eq!(textos(&d, 0, 9), ["um", "dois"]);
        std::fs::write(&p, "outro conteúdo, maior\n").unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Reescrito);
        std::fs::rename(&p, dir.path().join("a.1")).unwrap();
        std::fs::write(&p, "novo\n").unwrap();
        assert_eq!(d.conferir().unwrap(), Mudanca::Substituido);
    }

    fn conteudo() -> impl Strategy<Value = Vec<u8>> {
        let pedaco = prop_oneof![
            4 => "[a-zçã€😀\t ]{0,60}\r?\n".prop_map(String::into_bytes),
            2 => ("[a-zç€😀]{1,20}", 1usize..4000).prop_map(|(s, n)| s.repeat(n).into_bytes()),
            1 => prop::collection::vec(any::<u8>(), 0..300),
            1 => (any::<u8>(), 1usize..50_000).prop_map(|(b, n)| vec![b; n]),
        ];
        prop::collection::vec(pedaco, 0..25).prop_map(|v| v.concat())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        #[test]
        fn subir_desfaz_descer(
            dados in conteudo(),
            onde in any::<prop::sample::Index>(),
            n in 0i64..80,
            enc in prop::sample::select(vec![
                TextEncoding::Utf8, TextEncoding::Utf16Le,
                TextEncoding::Utf16Be, TextEncoding::Windows1252,
            ]),
        ) {
            let fonte = Arc::new(MemSource(dados.clone()));
            let d = Document::from_source(fonte, Some(enc)).unwrap();
            let todas = d.rows(d.snap(0).unwrap(), usize::MAX).unwrap();
            prop_assume!(!todas.is_empty());

            // Nenhuma linha visual passa do limite, e a última termina no fim do arquivo
            for par in todas.windows(2) {
                prop_assert!(par[1].offset > par[0].offset);
                prop_assert!(par[1].offset - par[0].offset <= 2 * SEG + 4);
            }
            prop_assert!(dados.len() as u64 - todas.last().unwrap().offset <= 2 * SEG + 4);

            let i = onde.index(todas.len());
            let t = todas[i].offset;
            let j = i + n as usize;
            let desceu = d.move_by(t, n).unwrap();
            if j < todas.len() {
                prop_assert_eq!(desceu, todas[j].offset);
                prop_assert_eq!(d.move_by(desceu, -n).unwrap(), t);
            } else {
                prop_assert_eq!(desceu, todas.last().unwrap().offset);
            }
            // Qualquer posição dentro da linha leva ao início dela
            let seguinte = todas.get(i + 1).map_or(dados.len() as u64, |r| r.offset);
            prop_assert_eq!(d.snap(seguinte - 1).unwrap(), t);
            prop_assert_eq!(
                d.end_top(n as usize + 1).unwrap(),
                todas[todas.len().saturating_sub(n as usize + 1)].offset
            );
        }
    }
}
