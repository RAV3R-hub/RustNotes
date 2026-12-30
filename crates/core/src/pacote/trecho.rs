//! A descompactação de um pacote e quem a usa: a lista de arquivos e o texto na tela.

use std::io;
use std::ops::Range;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use super::descompactado::{Alvo, AndamentoDaPassagem, Ouvinte, Passagem};
use super::extracao::Extracao;
use super::fluxo::incompleto;
use super::recentes::{ComRecentes, Recentes};
use super::recorte::Recorte;
use crate::document::Acessos;
use crate::index::LineIndex;
use crate::source::ByteSource;
use crate::vez::{DeFundo, Vez};

/// Quanto descompactar antes de decidir o que o pacote contém.
pub(crate) const AMOSTRA: usize = 64 << 10;

/// Uma só para o pacote inteiro, mesmo que se troque de arquivo dentro dele.
pub(crate) struct Descompactacao {
    passagem: Passagem,
    entrada: Arc<DeFundo>,
    /// Só na rede: evita baixar o mesmo trecho para cada leitor.
    recentes: Option<Arc<Recentes>>,
}

impl Descompactacao {
    pub fn preparar(a: &Acessos, alvo: &Alvo) -> io::Result<Self> {
        let recentes = a.rede.then(Arc::<Recentes>::default);
        let entrada = DeFundo::novo(a.mais_um(), Arc::default(), a.rede);
        let entrada = Arc::new(entrada);
        let da_passagem = com_recentes(entrada.clone(), recentes.as_ref());
        Ok(Self {
            passagem: Passagem::preparar(da_passagem, alvo, AMOSTRA)?,
            entrada,
            recentes,
        })
    }

    pub fn amostra(&self) -> Vec<u8> {
        self.passagem.amostra()
    }

    /// Começa a passagem para quem quer o texto inteiro à medida que ele sai.
    pub fn ouvir(&self, ouvinte: Ouvinte) {
        self.passagem.iniciar(None, 0, Some(ouvinte));
    }

    pub fn passagem(&self) -> &Passagem {
        &self.passagem
    }

    pub fn ocultar(&self, sim: bool) {
        self.entrada.ocultar(sim);
    }

    fn leitor(&self, fonte: &Arc<dyn ByteSource>) -> Arc<dyn ByteSource> {
        let fonte = com_recentes(fonte.clone(), self.recentes.as_ref());
        Arc::new(self.passagem.leitor(fonte))
    }
}

impl Drop for Descompactacao {
    fn drop(&mut self) {
        self.entrada.encerrar(); // a passagem é aguardada em seguida
    }
}

fn com_recentes(
    fonte: Arc<dyn ByteSource>,
    recentes: Option<&Arc<Recentes>>,
) -> Arc<dyn ByteSource> {
    match recentes {
        Some(r) => Arc::new(ComRecentes {
            fonte,
            recentes: r.clone(),
        }),
        None => fonte,
    }
}

/// O texto na tela.
#[derive(Clone)]
pub(crate) enum Trecho {
    /// Tudo o que sai da descompactação ou só um arquivo dentro dela.
    Passagem(Arc<Descompactacao>, Option<Range<u64>>),
    /// Um arquivo que está sendo extraído.
    Extracao(Arc<Extracao>),
}

impl Trecho {
    /// A passagem cede a vez a quem lê pela `vez`.
    pub fn novo(de: Arc<Descompactacao>, faixa: Option<Range<u64>>, vez: Arc<Vez>) -> Self {
        de.entrada.trocar_vez(vez);
        Self::Passagem(de, faixa)
    }

    /// Um trecho do meio pode ainda não ter chegado: espera o bastante para reconhecer o texto.
    pub fn esperar_o_comeco(&self, limite: Duration) {
        self.pedir(AMOSTRA as u64);
        if self.numera() {
            return; // o começo já foi lido, e a passagem só continua com o documento pronto
        }
        let t = Instant::now();
        while self.andamento().lendo
            && !self.na_fila()
            && self.feito() < AMOSTRA as u64
            && t.elapsed() < limite
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn na_fila(&self) -> bool {
        matches!(self, Self::Extracao(e) if e.na_fila())
    }

    pub fn ocultar(&self, sim: bool) {
        match self {
            Self::Passagem(de, _) => de.ocultar(sim),
            Self::Extracao(e) => e.ocultar(sim),
        }
    }

    /// Dois leitores: um para a tela e outro para as varreduras.
    pub fn leitores(&self, a: &Acessos) -> (Arc<dyn ByteSource>, Arc<dyn ByteSource>) {
        let (de, faixa) = match self {
            Self::Passagem(de, faixa) => (de, faixa),
            Self::Extracao(e) => return (e.tela.clone(), e.fundo.clone()),
        };
        let leitor = |fonte| -> Arc<dyn ByteSource> {
            let base = de.leitor(fonte);
            match faixa.clone() {
                Some(faixa) => Arc::new(Recorte { base, faixa }),
                None => base,
            }
        };
        (leitor(&a.tela), leitor(&a.fundo))
    }

    /// Um leitor para outra varredura. Se dividisse o da tela ou o do filtro, cada um faria o
    /// outro descompactar de novo. `None` se eles podem ser divididos.
    pub fn mais_um_leitor(&self) -> Option<Arc<dyn ByteSource>> {
        let Self::Passagem(de, faixa) = self else {
            return None;
        };
        let base = de.leitor(&(de.entrada.clone() as Arc<dyn ByteSource>));
        Some(match faixa.clone() {
            Some(faixa) => Arc::new(Recorte { base, faixa }),
            None => base,
        })
    }

    /// As linhas do texto inteiro são numeradas na própria passagem.
    pub fn numera(&self) -> bool {
        matches!(self, Self::Passagem(_, None))
    }

    pub fn iniciar(&self, indice: Arc<RwLock<LineIndex>>, inicio: u64) {
        if let Self::Passagem(de, None) = self {
            de.passagem.iniciar(Some(indice), inicio, None);
        }
    }

    pub fn soltar_indice(&self) {
        if let Self::Passagem(de, _) = self {
            de.passagem.soltar_indice();
        }
    }

    /// Quanto deste texto já pode ser lido.
    pub fn feito(&self) -> u64 {
        match self {
            Self::Passagem(de, Some(f)) => de.passagem.feito().min(f.end).saturating_sub(f.start),
            Self::Passagem(de, None) => de.passagem.feito(),
            Self::Extracao(e) => e.feito(),
        }
    }

    /// Uma extração vai sempre até o fim; o pedido só faz voltar de um erro.
    pub fn pedir(&self, ate: u64) {
        match self {
            Self::Passagem(de, Some(f)) => {
                de.passagem.pedir(f.start.saturating_add(ate).min(f.end));
            }
            Self::Passagem(de, None) => de.passagem.pedir(ate),
            Self::Extracao(e) => e.continuar(),
        }
    }

    /// Até onde a leitura foi pedida. Zero se está parada.
    pub fn pedido(&self) -> u64 {
        match self {
            Self::Passagem(de, _) => de.passagem.pedido(),
            Self::Extracao(_) => u64::MAX,
        }
    }

    pub fn pausar(&self) {
        if let Self::Passagem(de, _) = self {
            de.passagem.pausar();
        }
    }

    pub fn andamento(&self) -> AndamentoDaPassagem {
        let (de, f) = match self {
            Self::Passagem(de, Some(f)) => (de, f),
            Self::Passagem(de, None) => return de.passagem.andamento(),
            Self::Extracao(e) => return e.andamento(),
        };
        let a = de.passagem.andamento();
        if de.passagem.feito() >= f.end {
            return AndamentoDaPassagem {
                progresso: 1.0,
                terminou: true,
                // Um corte depois deste arquivo não o atinge; uma conferência errada pode atingir.
                dano: a.dano.filter(|_| !a.cortada),
                ..Default::default()
            };
        }
        let tamanho = (f.end - f.start).max(1);
        AndamentoDaPassagem {
            progresso: (self.feito() as f64 / tamanho as f64) as f32,
            andando: de.passagem.pedido() >= f.end,
            dano: a
                .dano
                .or_else(|| a.terminou.then(|| incompleto().to_string())),
            ..a
        }
    }
}
