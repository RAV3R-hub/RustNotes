//! Pacotes compactados: o texto de dentro é lido sem ser gravado em disco, exceto no `.7z`, que
//! é extraído para um temporário.
//!
//! Os nomes de dentro de um pacote servem só para mostrar. Nenhum vira caminho.

pub(crate) mod descompactado;
pub(crate) mod extracao;
mod fila;
pub(crate) mod fluxo;
mod listagem;
mod pontos;
mod recentes;
pub(crate) mod recorte;
mod sete;
mod tar;
pub(crate) mod temporario;
pub(crate) mod trecho;
mod zip;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

pub use descompactado::AndamentoDaPassagem;
pub use extracao::AndamentoDaExtracao;
pub use listagem::AndamentoDaLista;
pub use temporario::limpar_sobras;

use crate::contagem::travar;
use crate::document::{Acessos, Dentro, Document};
use crate::source::em_rede;
use crate::vez::{DeFundo, Vez};
use descompactado::Alvo;
use extracao::{Extracao, FOLGA_NO_DISCO};
use fluxo::Metodo;
use listagem::{Catador, Listagem, Percurso};
use sete::Sete;
use temporario::Local;
use trecho::Descompactacao;

/// Entradas demais ocupariam memória demais, e ninguém leria a lista.
const MAXIMO_DE_ENTRADAS: usize = 100_000;
/// Quanto esperar pela lista antes de mostrá-la incompleta.
const ESPERA_DA_LISTA: Duration = Duration::from_millis(300);
/// Um nome maior que isto aparece cortado.
const NOME_MAXIMO: usize = 300;
/// O mesmo em bytes, porque uma letra pode ocupar quatro.
const BYTES_DO_NOME: usize = 600;
/// Um pacote que precisa de mais que isto para ser descompactado só é aberto com confirmação.
const MEMORIA_SEM_PERGUNTAR: u64 = 64 << 20;

/// O que há em um arquivo do disco.
pub enum Conteudo {
    /// Um texto comum ou o único texto de um pacote.
    Texto(Box<Document>),
    /// Um pacote em que alguém precisa escolher.
    Lista(Box<Pacote>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Formato {
    Gzip,
    Zip,
    Tar,
    Sete,
    Rar,
}

/// Pelo conteúdo, porque a extensão pode estar errada.
fn reconhecer(comeco: &[u8]) -> Option<Formato> {
    match comeco {
        // O deflate é o único método do gzip, e três dos campos são reservados.
        [0x1F, 0x8B, 8, campos, ..] if campos & 0b1110_0000 == 0 => Some(Formato::Gzip),
        [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] | [b'P', b'K', 7, 8, ..] => {
            Some(Formato::Zip)
        }
        [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, ..] => Some(Formato::Sete),
        [b'R', b'a', b'r', b'!', 0x1A, 7, ..] => Some(Formato::Rar),
        _ if tar::e_tar(comeco) => Some(Formato::Tar),
        _ => None,
    }
}

/// Um arquivo dentro de um pacote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entrada {
    /// Só para mostrar: pode ter `..`, ser um caminho absoluto ou se repetir.
    pub nome: String,
    /// O que o pacote declara, que pode ser falso.
    pub tamanho: Option<u64>,
    /// Por que não dá para abrir.
    pub impedimento: Option<Impedimento>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Impedimento {
    Pasta,
    Atalho,
    Senha,
    Compressao,
    /// Dispositivo ou outra coisa que não é um arquivo.
    Especial,
    /// Os trechos vazios não estão no pacote, e mostrar só o resto enganaria.
    Esparso,
}

impl Impedimento {
    pub fn motivo(self) -> &'static str {
        match self {
            Self::Pasta => "pasta",
            Self::Atalho => "atalho",
            Self::Senha => "protegido por senha",
            Self::Compressao => "compressão não suportada",
            Self::Especial => "não é um arquivo comum",
            Self::Esparso => "arquivo esparso, não suportado",
        }
    }
}

/// Como chegar ao conteúdo das entradas.
enum Interno {
    /// A descompactação já começou, para saber o que há dentro.
    Gzip(Alvo, Mutex<Option<Arc<Descompactacao>>>),
    Zip(Vec<zip::Interna>),
    Tar(Percurso),
    TarGz(Arc<Descompactacao>),
    Sete(Arc<Sete>),
}

/// O que a extração de um arquivo do `.7z` vai exigir.
#[derive(Clone, Debug, PartialEq)]
pub struct Preparo {
    /// Memória para descompactar.
    pub memoria: u64,
    /// Tamanho do arquivo, que vai para um temporário.
    pub tamanho: u64,
    /// Tamanho dos arquivos que precisam ser descompactados antes dele.
    pub anteriores: u64,
    /// Espaço livre no disco dos temporários.
    pub livre: u64,
    pub rede: bool,
}

impl Preparo {
    /// A extração só começa se alguém concordar?
    pub fn pergunta(&self) -> bool {
        self.rede || self.memoria > MEMORIA_SEM_PERGUNTAR
    }

    /// Quanto falta de espaço em disco. Zero se cabe.
    pub fn falta(&self) -> u64 {
        let precisa = self.tamanho.saturating_add(FOLGA_NO_DISCO);
        precisa.saturating_sub(self.livre)
    }
}

pub struct Pacote {
    caminho: PathBuf,
    // Antes dos acessos: quem percorre o pacote para primeiro.
    interno: Interno,
    lista: Arc<Listagem>,
    acessos: Acessos,
    /// Onde o `.7z` é extraído.
    local: Local,
}

pub fn abrir(caminho: &Path) -> io::Result<Conteudo> {
    abrir_como(caminho, em_rede(caminho))
}

/// `rede` poupa a conexão, como em `Document::open_como`.
pub fn abrir_como(caminho: &Path, rede: bool) -> io::Result<Conteudo> {
    abrir_esperando(caminho, rede, ESPERA_DA_LISTA)
}

fn abrir_esperando(caminho: &Path, rede: bool, espera: Duration) -> io::Result<Conteudo> {
    let acessos = Acessos::abrir(caminho, rede)?;
    let Some(formato) = reconhecer(&acessos.comeco) else {
        if sete::e_uma_parte(caminho) {
            return Err(sete::dividido());
        }
        return Document::de_acessos(acessos).map(|d| Conteudo::Texto(Box::new(d)));
    };
    let pacote = Pacote::ler(caminho, acessos, formato)?;
    pacote.esperar_lista(espera, |_| false);
    let a = pacote.andamento_da_lista();
    if a.completa && pacote.entradas().is_empty() {
        let vazio = || "o pacote está vazio".into();
        return Err(io::Error::other(a.dano.unwrap_or_else(vazio)));
    }
    match pacote.unica() {
        // Uma extração pode precisar de confirmação, e a anterior deve terminar antes.
        Some(_) if formato == Formato::Sete => Ok(Conteudo::Lista(Box::new(pacote))),
        Some(i) => pacote.abrir(i).map(|d| Conteudo::Texto(Box::new(d))),
        None => Ok(Conteudo::Lista(Box::new(pacote))),
    }
}

impl Pacote {
    fn ler(caminho: &Path, acessos: Acessos, formato: Formato) -> io::Result<Self> {
        let (interno, lista) = match formato {
            Formato::Gzip => Self::ler_gzip(caminho, &acessos)?,
            Formato::Zip => {
                let lista = zip::listar(&acessos.tela)?;
                let entradas = Listagem::pronta(lista.entradas);
                (Interno::Zip(lista.internas), Arc::new(entradas))
            }
            Formato::Tar => {
                let lista = Arc::<Listagem>::default();
                let fonte = DeFundo::novo(acessos.mais_um(), Arc::default(), acessos.rede);
                (Interno::Tar(Percurso::novo(fonte, lista.clone())), lista)
            }
            Formato::Sete => {
                let (entradas, sete) = sete::listar(&acessos.tela, caminho)?;
                let entradas = Listagem::pronta(entradas);
                (Interno::Sete(Arc::new(sete)), Arc::new(entradas))
            }
            Formato::Rar => return Err(io::Error::other("arquivos .rar não são suportados")),
        };
        Ok(Self {
            caminho: caminho.to_owned(),
            interno,
            lista,
            acessos,
            local: Local::padrao(),
        })
    }

    /// Um texto só ou um `.tar` compactado: só dá para saber olhando dentro.
    fn ler_gzip(caminho: &Path, acessos: &Acessos) -> io::Result<(Interno, Arc<Listagem>)> {
        let alvo = Alvo {
            faixa: 0..acessos.tela.len()?,
            metodo: Metodo::Gzip,
            esperado: None,
        };
        let de = Arc::new(Descompactacao::preparar(acessos, &alvo)?);
        if reconhecer(&de.amostra()) != Some(Formato::Tar) {
            let nome = caminho.file_stem().unwrap_or_default();
            let entrada = Entrada {
                nome: nome_para_mostrar(&nome.to_string_lossy()),
                tamanho: None,
                impedimento: None,
            };
            let lista = Arc::new(Listagem::pronta(vec![entrada]));
            return Ok((Interno::Gzip(alvo, Mutex::new(Some(de))), lista));
        }
        let lista = Arc::<Listagem>::default();
        let mut catador = Catador::novo(lista.clone());
        let mut lidos = 0;
        de.ouvir(Box::new(move |t| match t {
            Some(t) => {
                lidos += t.len() as u64;
                catador.trecho(t);
            }
            None => catador.acabou(lidos),
        }));
        if !acessos.rede {
            de.passagem().pedir(u64::MAX);
        }
        Ok((Interno::TarGz(de), lista))
    }

    pub fn caminho(&self) -> &Path {
        &self.caminho
    }

    pub fn entradas(&self) -> RwLockReadGuard<'_, Vec<Entrada>> {
        let entradas = self.lista.entradas.read();
        entradas.unwrap_or_else(PoisonError::into_inner)
    }

    /// Para a tela acompanhar: a lista só cresce.
    pub fn entradas_compartilhadas(&self) -> Arc<RwLock<Vec<Entrada>>> {
        self.lista.entradas.clone()
    }

    pub fn andamento_da_lista(&self) -> AndamentoDaLista {
        // Quem lê vem antes: ele pode terminar entre uma consulta e outra.
        match &self.interno {
            Interno::Gzip(..) | Interno::Zip(_) | Interno::Sete(_) => self.lista.andamento(),
            Interno::Tar(p) => {
                let s = p.andamento();
                let a = self.lista.andamento();
                AndamentoDaLista {
                    completa: a.completa,
                    dano: a.dano,
                    progresso: a.progresso.max(s.progresso),
                    ..s
                }
            }
            Interno::TarGz(de) => {
                let p = de.passagem().andamento();
                let a = self.lista.andamento();
                AndamentoDaLista {
                    progresso: a.progresso.max(p.progresso),
                    // Depois do fim do texto, a lista ainda é fechada.
                    andando: p.andando || (p.terminou && !a.completa),
                    erro: p.erro.filter(|_| !a.completa),
                    dano: p.dano.or(a.dano),
                    completa: a.completa,
                }
            }
        }
    }

    /// Lê a lista até o fim, mesmo pela rede.
    pub fn continuar_lista(&self) {
        match &self.interno {
            Interno::Gzip(..) | Interno::Zip(_) | Interno::Sete(_) => {}
            Interno::Tar(p) => p.continuar(),
            Interno::TarGz(de) => de.passagem().pedir(u64::MAX),
        }
    }

    pub fn parar_lista(&self) {
        match &self.interno {
            Interno::Gzip(..) | Interno::Zip(_) | Interno::Sete(_) => {}
            Interno::Tar(p) => p.pausar(),
            Interno::TarGz(de) => de.passagem().pausar(),
        }
    }

    /// Espera a lista ficar completa, parar ou ter o que `basta` procura.
    pub fn esperar_lista(&self, limite: Duration, basta: impl Fn(&[Entrada]) -> bool) {
        let t = Instant::now();
        while t.elapsed() < limite && !basta(&self.entradas()) {
            let a = self.andamento_da_lista();
            if a.completa || !a.andando {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A lista está em uma aba que não aparece.
    pub fn ocultar(&self, sim: bool) {
        match &self.interno {
            Interno::Gzip(..) | Interno::Zip(_) | Interno::Sete(_) => {}
            Interno::Tar(p) => p.ocultar(sim),
            Interno::TarGz(de) => de.ocultar(sim),
        }
    }

    pub fn em_rede(&self) -> bool {
        self.acessos.rede
    }

    /// Espera a entrada `i`. Pela rede, não baixa o que vem depois dela.
    pub fn procurar(&self, i: usize, limite: Duration) {
        self.continuar_lista();
        self.esperar_lista(limite, |e| e.len() > i);
        if self.em_rede() && matches!(self.interno, Interno::TarGz(_)) {
            self.parar_lista();
        }
    }

    /// Listar de novo exigiria percorrer o pacote inteiro.
    pub fn demora_para_listar(&self) -> bool {
        matches!(self.interno, Interno::Tar(_) | Interno::TarGz(_))
    }

    /// O único arquivo do pacote, se a lista está completa e for possível abri-lo.
    pub fn unica(&self) -> Option<usize> {
        if !self.lista.andamento().completa {
            return None;
        }
        let entradas = self.entradas();
        let mut arquivos = entradas
            .iter()
            .enumerate()
            .filter(|(_, e)| e.impedimento != Some(Impedimento::Pasta));
        let (i, e) = arquivos.next()?;
        (arquivos.next().is_none() && e.impedimento.is_none()).then_some(i)
    }

    /// O que é preciso para extrair a entrada `i`. `None` se ela não é extraída.
    pub fn preparo(&self, i: usize) -> io::Result<Option<Preparo>> {
        let abre = self
            .entradas()
            .get(i)
            .is_some_and(|e| e.impedimento.is_none());
        let Interno::Sete(sete) = &self.interno else {
            return Ok(None);
        };
        let Some(e) = sete.exigido(i).filter(|_| abre) else {
            return Ok(None);
        };
        Ok(Some(Preparo {
            memoria: e.memoria,
            tamanho: e.tamanho,
            anteriores: e.anteriores,
            livre: self.local.livre()?,
            rede: self.em_rede(),
        }))
    }

    /// Abre a entrada `i`, que não pode ter impedimento nem precisar de confirmação.
    pub fn abrir(&self, i: usize) -> io::Result<Document> {
        self.abrir_se(i, |p| !p.pergunta())
    }

    /// Depois que alguém concordou com o que está em `aceito`.
    pub fn abrir_confirmado(&self, i: usize, aceito: &Preparo) -> io::Result<Document> {
        self.abrir_se(i, |p| !p.pergunta() || p.memoria <= aceito.memoria)
    }

    /// Começa a extrair a entrada `i`, se `pode`. `None` se ela está vazia.
    fn extrair(
        &self,
        sete: &Arc<Sete>,
        i: usize,
        pode: impl Fn(&Preparo) -> bool,
    ) -> io::Result<Option<Extracao>> {
        let Some((p, e)) = self.preparo(i)?.zip(sete.exigido(i)) else {
            return Ok(None);
        };
        if !pode(&p) {
            return Err(io::Error::other(
                "é preciso confirmar antes de descompactar",
            ));
        }
        if p.falta() > 0 {
            return Err(io::Error::other(format!(
                "falta espaço em disco. O arquivo tem {}, há {} livres, e faltam {}, contando uma \
                 folga de {}",
                tamanho_legivel(p.tamanho),
                tamanho_legivel(p.livre),
                tamanho_legivel(p.falta()),
                tamanho_legivel(FOLGA_NO_DISCO),
            )));
        }
        let (a, local) = (&self.acessos, self.local.clone());
        Extracao::iniciar(a, sete.clone(), i, e, local).map(Some)
    }

    fn abrir_se(&self, i: usize, pode: impl Fn(&Preparo) -> bool) -> io::Result<Document> {
        let sumiu = || io::Error::other("esse arquivo não está mais no pacote");
        let impedimento = self.entradas().get(i).ok_or_else(sumiu)?.impedimento;
        if let Some(por) = impedimento {
            return Err(io::Error::other(por.motivo()));
        }
        let a = &self.acessos;
        let dentro = match &self.interno {
            Interno::Gzip(alvo, pronta) => {
                let de = match travar(pronta).take() {
                    Some(de) => de,
                    None => Arc::new(Descompactacao::preparar(a, alvo)?),
                };
                Dentro::Compactado(de, None)
            }
            Interno::Zip(internas) => {
                let interna = internas.get(i).ok_or_else(sumiu)?;
                match interna.onde(&*a.tela)? {
                    (faixa, None) => Dentro::Inteiro(faixa),
                    (_, Some(alvo)) => {
                        let de = Descompactacao::preparar(a, &alvo)?;
                        Dentro::Compactado(Arc::new(de), None)
                    }
                }
            }
            Interno::Tar(_) => Dentro::Inteiro(self.lista.faixa(i).ok_or_else(sumiu)?),
            Interno::TarGz(de) => {
                let faixa = self.lista.faixa(i).ok_or_else(sumiu)?;
                Dentro::Compactado(de.clone(), Some(faixa))
            }
            Interno::Sete(sete) => match self.extrair(sete, i, pode)? {
                Some(e) => Dentro::Extraido(e),
                None => Dentro::Inteiro(0..0),
            },
        };
        let vez: Arc<Vez> = Arc::default();
        if let Interno::Tar(p) = &self.interno {
            p.trocar_vez(vez.clone());
        }
        let doc = Document::de_pacote(a, dentro, vez)?;
        if reconhecer(&doc.primeiros_bytes(512)?).is_some() {
            return Err(io::Error::other(
                "é outro pacote compactado dentro deste; extraia-o antes de abrir",
            ));
        }
        Ok(doc)
    }
}

/// Como `10,0 GB`.
pub fn tamanho_legivel(bytes: u64) -> String {
    let mut valor = bytes as f64;
    let mut unidade = "bytes";
    for u in ["KB", "MB", "GB", "TB"] {
        if valor < 1024.0 {
            break;
        }
        valor /= 1024.0;
        unidade = u;
    }
    if unidade == "bytes" {
        format!("{bytes} bytes")
    } else {
        format!("{valor:.1} {unidade}").replace('.', ",")
    }
}

/// Um nome não pode esconder o que é: controles e inversões de direção ficam visíveis.
fn nome_para_mostrar(nome: &str) -> String {
    let estranho = |c: char| {
        c.is_control()
            || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
    };
    let limpo = |c| if estranho(c) { '·' } else { c };
    if nome.len() <= BYTES_DO_NOME && nome.chars().count() <= NOME_MAXIMO {
        return nome.chars().map(limpo).collect();
    }
    // O fim diz mais que o começo: é onde ficam o nome do arquivo e a extensão.
    let mut bytes = '…'.len_utf8();
    let cabe = |c: &char| {
        bytes += c.len_utf8();
        bytes <= BYTES_DO_NOME
    };
    let fim = nome.chars().rev().map(limpo).take(NOME_MAXIMO - 1);
    let fim: Vec<char> = fim.take_while(cabe).collect();
    std::iter::once('…').chain(fim.into_iter().rev()).collect()
}

#[cfg(test)]
mod testes;
