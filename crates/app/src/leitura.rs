//! Thread de leitura: dona do documento, atende pedidos e publica a tela mais recente.
//!
//! A interface só envia pedidos e copia a última tela pronta. Assim, um disco lento atrasa as
//! linhas novas, mas nunca trava a janela.

use std::io;
use std::mem::discriminant;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use rustnotes_core::area::Texto;
use rustnotes_core::cabecalho::{Cabecalho, Formato};
use rustnotes_core::consulta::{Consulta, Padrao};
use rustnotes_core::copia::{Copiado, Faixa, LIMITE};
use rustnotes_core::criterio::{Criterios, Registro};
use rustnotes_core::diagnostico;
use rustnotes_core::document::{Conferido, Document, LineLookup, Mudanca, Row};
use rustnotes_core::encoding::TextEncoding;
use rustnotes_core::fio;
use rustnotes_core::pacote::{
    self, AndamentoDaLista, AndamentoDaPassagem, Conteudo, Entrada, Pacote, Preparo,
    tamanho_legivel,
};
use rustnotes_core::periodo::Momento;
use rustnotes_core::source::MemSource;
use rustnotes_core::tarefas::{Andamento, Leitura as Lido, Salto, Sentido};

use crate::extrair::{Gravacao, Gravador};
use crate::filtros::{CamposEmUso, EmUso, Periodo, ate_o_minuto};
use crate::viewer::{Nav, Pagina, Viewer, coalesce};

mod editar;

use editar::EmEdicao;
pub use editar::{Andada, Comando, Marcado, ResumoDaEdicao, Salvar, VistaDaEdicao};

/// Ao recarregar, quanto esperar até a mesma entrada aparecer na lista.
const ESPERA_DA_ENTRADA: Duration = Duration::from_secs(10);
const INTERVALO_PROCURANDO: Duration = Duration::from_millis(10);
const INTERVALO_TRABALHANDO: Duration = Duration::from_millis(100);
/// De quanto em quanto tempo confere o arquivo no disco com o modo ao vivo ligado ou pausado.
const INTERVALO_AO_VIVO: Duration = Duration::from_millis(250);
const INTERVALO_PARADO: Duration = Duration::from_secs(1);
const INTERVALO_AO_VIVO_NA_REDE: Duration = Duration::from_secs(1);
const INTERVALO_NA_REDE: Duration = Duration::from_secs(5);
/// De quanto em quanto tempo ver se um arquivo da rede já pode ser fechado. Não usa a rede.
const INTERVALO_DO_DESCANSO: Duration = Duration::from_secs(1);
/// Uma aba que não aparece só atualiza o resumo.
const INTERVALO_OCULTA: Duration = Duration::from_millis(500);
const ESPERA_DAS_NOVAS: Duration = Duration::from_millis(30);
/// A partir disto, copiar demora o bastante para valer um aviso de que terminou.
const COPIA_GRANDE: usize = 1 << 20;
const AREA_OCUPADA: &str = "Não foi possível copiar: outro programa está usando a área de \
     transferência. Tente de novo.";
const OUTRO_TEXTO: &str =
    "O arquivo foi reescrito no disco. Nada foi copiado; recarregue e selecione de novo.";

pub enum Pedido {
    Abrir(PathBuf),
    Recarregar,
    /// Mostra o que chegou, com o modo ao vivo desligado.
    MostrarNovo,
    Navegar(Nav),
    Visiveis(usize),
    /// Numeração a partir de 1, como na tela.
    IrParaLinha(u64),
    Codificacao(TextEncoding),
    PararIndexacao,
    ContinuarIndexacao,
    Filtrar(Option<Consulta>),
    /// O começo e o fim, como foram escritos. Vazios, não limitam.
    Periodo(String, String),
    /// Do fim do log para trás.
    UltimosMinutos(u32),
    /// O período passa a começar ou a terminar neste instante.
    ComecarEm(i64),
    TerminarEm(i64),
    /// PID, thread e sessão, como foram escritos.
    Campos([String; 3]),
    /// Troca só um deles.
    Campo(usize, String),
    /// O cabeçalho da linha neste deslocamento, para o menu dela.
    LerCabecalho(u64, Versao),
    LimparFiltros,
    /// Lê também a parte do arquivo que o período dispensou.
    ExaminarTudo,
    Buscar(Option<Consulta>),
    Proxima,
    Anterior,
    /// Ligar também retoma, quando está pausado.
    AoVivo(bool),
    /// Abre um arquivo da lista que está na tela.
    EscolherEntrada(usize),
    /// Respostas à pergunta que está na tela.
    Descompactar,
    NaoDescompactar,
    CancelarDescompactacao,
    FecharLista,
    /// Lê o pacote até a lista ficar completa.
    ContinuarLista,
    PararLista,
    /// Mostra de novo os arquivos do pacote aberto.
    ListarPacote,
    /// Desiste de ir ao fim quando o pacote terminar de ser lido.
    CancelarIda,
    /// Copia um trecho da tela com esta versão.
    Copiar(Faixa, Versao),
    CancelarCopia,
    /// Grava neste arquivo as linhas filtradas do que estava na tela com esta versão.
    Gravar(PathBuf, Versao),
    ConfirmarGravacao,
    /// Dá outro nome ao que já foi gravado.
    GravarComo(PathBuf),
    CancelarGravacao,
    DispensarGravacao,
    /// Alguém está usando o que vê: a tela não deve andar sozinha.
    PausarAoVivo,
    /// A aba deixou de aparecer ou voltou.
    Ocultar(bool),
    /// Com o que está selecionado.
    PermitirEdicao(Option<Marcado>),
    /// Perde o que não foi salvo.
    EncerrarEdicao,
    /// Os números crescem, e a tela diz qual foi o último atendido.
    Editar(Comando, u64),
    ConfirmarSalvar,
    CancelarSalvar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AoVivo {
    /// O conteúdo é o do momento em que o arquivo foi aberto ou o modo foi desligado.
    Desligado,
    /// A tela acompanha o fim do arquivo.
    Ligado,
    /// As linhas novas são lidas, mas a tela não se move sozinha, nem quando está no fim.
    Pausado,
}

/// Enquanto for igual, uma posição na tela leva ao mesmo texto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Versao {
    geracao: u64,
    reaberturas: u64,
    codificacao: TextEncoding,
    /// Muda a cada mudança no texto.
    revisao: u64,
}

impl Versao {
    pub fn geracao(&self) -> u64 {
        self.geracao
    }
}

/// Retrato do documento, pronto para desenhar.
pub struct Vista {
    pub caminho: PathBuf,
    /// Muda quando outro arquivo é aberto: filtro, busca e modo ao vivo recomeçam.
    pub geracao: u64,
    pub versao: Versao,
    pub tamanho: u64,
    pub codificacao: TextEncoding,
    /// Em bytes ou, com filtro, em linhas filtradas.
    pub topo: u64,
    pub topo_do_fim: u64,
    pub linhas: Vec<Row>,
    /// Trechos encontrados pela busca em cada uma das `linhas`.
    pub destaques: Vec<Vec<Range<usize>>>,
    /// Início da linha em que a busca parou.
    pub atual: Option<u64>,
    /// Linhas contadas até agora e se a contagem terminou.
    pub total: (u64, bool),
    pub progresso: f32,
    /// A indexação não foi pedida ou foi interrompida.
    pub parada: bool,
    /// O arquivo está na rede: a indexação só começa quando alguém pede.
    pub rede: bool,
    /// O arquivo está na rede, mesmo que o texto dele já tenha sido descompactado aqui.
    pub origem_na_rede: bool,
    pub erro_do_indice: Option<String>,
    /// O arquivo no disco não é mais o que está aberto.
    pub mudou: bool,
    /// Chegou texto que a tela não mostra, porque o modo ao vivo está desligado.
    pub ha_novo: bool,
    /// Depois de recarregar, falta saber se o servidor tem mais.
    pub confirmando: bool,
    pub filtro: Option<Andamento>,
    /// Os filtros em uso, que podem não ser os que estão sendo digitados.
    pub filtros: Vec<EmUso>,
    /// As linhas deste arquivo têm data e hora.
    pub tem_datas: bool,
    /// As linhas deste arquivo têm PID, thread e sessão.
    pub tem_campos: bool,
    pub periodo: VistaDoPeriodo,
    pub campos: VistaDosCampos,
    pub busca: Option<Andamento>,
    pub erro_do_filtro: Option<String>,
    pub erro_da_busca: Option<String>,
    /// Uma próxima ou anterior ainda não foi encontrada.
    pub procurando: bool,
    pub ao_vivo: AoVivo,
    /// Linhas que chegaram desde que a tela esteve no fim. `None`: há, mas falta contar.
    pub linhas_novas: Option<u64>,
    /// Quanto já foi lido do trecho a copiar.
    pub copiando: Option<f32>,
    pub pacote: Option<VistaDoPacote>,
    /// O texto pode ser alterado.
    pub edicao: Option<VistaDaEdicao>,
}

pub struct VistaDosCampos {
    pub em_uso: Vec<EmUso>,
    /// Só valem quando a revisão muda.
    pub textos: [String; 3],
    pub revisao: u64,
    pub erro: Option<String>,
}

pub struct VistaDoPeriodo {
    pub em_uso: Option<EmUso>,
    /// O começo e o fim completos, para os campos. Só valem quando a revisão muda.
    pub textos: [String; 2],
    pub revisao: u64,
    pub erro: Option<String>,
    /// De quando a quando o log vai. Só se nenhuma linha aparece.
    pub log: Option<[String; 2]>,
}

/// O que a tela mostra a mais quando o texto está em um pacote.
pub struct VistaDoPacote {
    /// O arquivo escolhido na lista. `None` se o pacote só tem um.
    pub entrada: Option<String>,
    /// A descompactação, enquanto ela não termina.
    pub passagem: Option<AndamentoDaPassagem>,
    /// O pacote está incompleto ou danificado.
    pub dano: Option<String>,
    pub parece_texto: bool,
    /// A tela vai ao fim quando a descompactação terminar.
    pub indo_ao_fim: bool,
}

/// Arquivos de um pacote, para alguém escolher.
pub struct Lista {
    pub caminho: PathBuf,
    pub rede: bool,
    /// Só cresce, enquanto o pacote é lido.
    pub entradas: Arc<RwLock<Vec<Entrada>>>,
}

/// Um arquivo que só é extraído se alguém concordar.
#[derive(Debug)]
pub struct Pergunta {
    pub nome: String,
    pub preparo: Preparo,
}

/// O que o botão de um aviso faz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Oferta {
    Numerar,
    LerAteOFim,
}

/// O que a aba mostra ao lado do nome, mesmo quando o texto não aparece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resumo {
    /// Porcentagem do trabalho em andamento.
    pub feito: Option<u32>,
    /// Quantas linhas chegaram. `None`: há, mas falta contar.
    pub linhas_novas: Option<u64>,
    /// O arquivo mudou no disco, ou o trabalho parou por um erro.
    pub atencao: bool,
}

impl Default for Resumo {
    fn default() -> Self {
        Self {
            feito: None,
            linhas_novas: Some(0),
            atencao: false,
        }
    }
}

#[derive(Clone, Default)]
pub struct Tela {
    pub vista: Option<Arc<Vista>>,
    pub erro: Option<String>,
    pub aviso: Option<String>,
    /// O aviso oferece ler o arquivo inteiro.
    pub oferta: Option<Oferta>,
    pub lista: Option<Arc<Lista>>,
    pub andamento_da_lista: AndamentoDaLista,
    pub pergunta: Option<Arc<Pergunta>>,
    pub resumo: Resumo,
    /// Um arquivo foi pedido e ainda não abriu nem falhou.
    pub abrindo: bool,
    /// O último cabeçalho pedido e a linha que o pediu.
    pub cabecalho: Option<(u64, Versao, Option<Cabecalho>)>,
    /// Do resultado dos filtros. Continua mesmo que outro texto apareça.
    pub gravacao: Option<Arc<Gravacao>>,
    /// `None` se a edição não está ligada.
    pub edicao: Option<ResumoDaEdicao>,
    pub salvar: Option<Arc<Salvar>>,
}

impl Tela {
    pub fn vazia(&self) -> bool {
        self.vista.is_none() && self.lista.is_none() && self.pergunta.is_none() && !self.abrindo
    }

    /// Não há nada além da mensagem de erro.
    pub fn nao_abriu(&self) -> Option<&str> {
        self.erro.as_deref().filter(|_| self.vazia())
    }
}

pub struct Leitura {
    envia: Sender<(Instant, Pedido)>,
    tela: Arc<Mutex<Tela>>,
    #[cfg(test)]
    copiado: Arc<Mutex<Option<String>>>,
}

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Leitura {
    /// `avisar` é chamado sempre que há uma tela nova.
    pub fn iniciar(avisar: impl Fn() + Send + 'static) -> Self {
        Self::iniciar_abrindo(pacote::abrir, avisar)
    }

    #[cfg(test)]
    pub(crate) fn iniciar_com(
        abrir: impl Fn(&Path) -> io::Result<Document> + Send + 'static,
        avisar: impl Fn() + Send + 'static,
    ) -> Self {
        let abrir = move |p: &Path| abrir(p).map(|d| Conteudo::Texto(Box::new(d)));
        Self::iniciar_abrindo(abrir, avisar)
    }

    pub(crate) fn iniciar_abrindo(
        abrir: impl Fn(&Path) -> io::Result<Conteudo> + Send + 'static,
        avisar: impl Fn() + Send + 'static,
    ) -> Self {
        let (envia, recebe) = channel();
        let trabalho = Trabalho::novo(abrir, avisar);
        let tela = trabalho.tela.clone();
        #[cfg(test)]
        let copiado = trabalho.copiado.clone();
        // Uma thread nova por aba faria a memória crescer: ver `fio`.
        fio::iniciar(move || trabalho.executar(&recebe));
        Self {
            envia,
            tela,
            #[cfg(test)]
            copiado,
        }
    }

    /// Nunca espera pelo disco.
    pub fn pedir(&self, pedido: Pedido) {
        if matches!(pedido, Pedido::Abrir(_)) {
            travar(&self.tela).abrindo = true;
        }
        if self.envia.send((Instant::now(), pedido)).is_err() {
            let mut tela = travar(&self.tela);
            tela.abrindo = false;
            tela.erro = Some(
                "A leitura parou por um erro interno. Feche esta aba e abra o arquivo de novo."
                    .into(),
            );
        }
    }

    pub fn tela(&self) -> Tela {
        travar(&self.tela).clone()
    }

    /// O que iria para a área de transferência, entregue uma única vez.
    #[cfg(test)]
    pub(crate) fn pegar_copiado(&self) -> Option<String> {
        travar(&self.copiado).take()
    }

    pub fn dispensar_mensagens(&self) {
        let mut tela = travar(&self.tela);
        tela.erro = None;
        tela.aviso = None;
        tela.oferta = None;
    }
}

/// O termo em uso no filtro ou na busca.
#[derive(Default)]
struct Termo {
    consulta: Option<Consulta>,
    padrao: Option<Arc<Padrao>>,
    /// O último termo pedido é inválido; o anterior continua valendo.
    erro: Option<String>,
}

impl Termo {
    /// Devolve `true` se o termo em uso mudou.
    fn trocar(&mut self, consulta: Option<Consulta>, enc: TextEncoding) -> bool {
        self.erro = None;
        let consulta = consulta.filter(|c| !c.texto.is_empty());
        if consulta == self.consulta {
            return false;
        }
        match consulta.as_ref().map(|c| Padrao::novo(c, enc)).transpose() {
            Ok(p) => {
                self.padrao = p.map(Arc::new);
                self.consulta = consulta;
                true
            }
            Err(e) => {
                self.erro = Some(e);
                false
            }
        }
    }

    fn refazer(&mut self, enc: TextEncoding) {
        let consulta = self.consulta.take();
        self.trocar(consulta, enc);
    }
}

struct Aberto {
    caminho: PathBuf,
    geracao: u64,
    doc: Document,
    /// O arquivo escolhido em um pacote que tem vários.
    entrada: Option<(usize, String)>,
    /// Para voltar à lista sem percorrer o pacote de novo, quando isso demora.
    pacote: Option<Arc<Pacote>>,
    /// A extração com que alguém concordou, para recarregar sem perguntar de novo.
    aceito: Option<Preparo>,
    indo_ao_fim: bool,
    viewer: Viewer,
    /// Escolhida no menu; vale também para o arquivo que substituir este.
    codificacao: Option<TextEncoding>,
    /// O arquivo do disco foi trocado, reescrito ou encolheu.
    trocado: bool,
    /// Tamanho do arquivo no disco, se ele cresceu e ninguém pediu para ver.
    novo: Option<u64>,
    /// Alguém recarregou quando o Windows ainda podia informar o tamanho antigo.
    confirmando: bool,
    /// As posições da tela podem levar a outro texto.
    outro_texto: bool,
    /// Quantas vezes o mesmo caminho foi aberto de novo.
    reaberturas: u64,
    /// Porcentagem da cópia que a tela mostra.
    copiando: Option<u32>,
    mudou: bool,
    filtro: Termo,
    periodo: Periodo,
    campos: CamposEmUso,
    /// O último formato de data reconhecido: um log recém-trocado pode estar vazio.
    formato: Option<Formato>,
    /// Quanto o filtro lia na última rodada, e a primeira linha da tela.
    lia: Option<Lido>,
    topo_filtrado: u64,
    busca: Termo,
    atual: Option<u64>,
    /// Do último salto pedido.
    sentido: Sentido,
    ao_vivo: AoVivo,
    /// Tamanho do arquivo na última vez em que a tela esteve no fim.
    visto: u64,
    conferido: Option<Instant>,
    /// Conferência em andamento em outra thread, porque a rede pode demorar.
    conferindo: Option<Receiver<io::Result<Conferido>>>,
    /// A aba não aparece.
    oculto: bool,
    revisao: u64,
    edicao: Option<EmEdicao>,
}

impl Aberto {
    fn novo(
        caminho: PathBuf,
        geracao: u64,
        doc: Document,
        entrada: Option<(usize, String)>,
        visiveis: usize,
    ) -> Self {
        Self {
            caminho,
            geracao,
            visto: doc.len(),
            doc,
            entrada,
            pacote: None,
            aceito: None,
            indo_ao_fim: false,
            viewer: Viewer::novo(visiveis),
            codificacao: None,
            trocado: false,
            novo: None,
            confirmando: false,
            outro_texto: false,
            reaberturas: 0,
            copiando: None,
            mudou: false,
            filtro: Termo::default(),
            periodo: Periodo::default(),
            campos: CamposEmUso::default(),
            formato: None,
            lia: None,
            topo_filtrado: 0,
            busca: Termo::default(),
            atual: None,
            sentido: Sentido::Proxima,
            ao_vivo: AoVivo::Desligado,
            conferido: None,
            conferindo: None,
            oculto: false,
            revisao: 0,
            edicao: None,
        }
    }

    /// O texto está, ou estará, em um temporário.
    fn extraido(&self) -> bool {
        self.doc.passagem().is_some_and(|p| p.extracao.is_some())
    }

    fn versao(&self) -> Versao {
        Versao {
            geracao: self.geracao,
            reaberturas: self.reaberturas,
            codificacao: self.doc.encoding(),
            revisao: self.revisao,
        }
    }

    /// Depois desta mudança no disco, as posições da tela levam a outro texto.
    fn vira_outro_texto(&self, m: &Mudanca) -> bool {
        match m {
            // Um arquivo substituído continua aberto como era.
            Mudanca::Nenhuma | Mudanca::Substituido => false,
            // O temporário de uma extração não muda com o pacote.
            _ if self.extraido() => false,
            Mudanca::Cresceu { .. } => self.doc.em_pacote(),
            Mudanca::Encolheu | Mudanca::Reescrito => true,
        }
    }

    /// Confere na hora, a não ser pela rede, que pode demorar.
    fn e_outro_texto(&mut self) -> bool {
        if !self.outro_texto && !self.doc.em_rede() {
            let conferido = self.doc.conferir();
            self.outro_texto = conferido.is_ok_and(|m| self.vira_outro_texto(&m));
        }
        self.outro_texto
    }

    /// Índice, filtro ou busca ainda têm o que fazer.
    fn trabalhando(&self) -> bool {
        let falta = |a: Option<Andamento>| a.is_some_and(|a| !a.terminou && a.erro.is_none());
        let indexando =
            !self.doc.line_count().1 && self.doc.indexando() && self.doc.index_error().is_none();
        if self.doc.falta_texto() && !indexando {
            // Sem a passagem, o filtro e a busca não têm mais o que examinar.
            // O último trecho pode ter chegado depois de a tela olhar.
            return self.doc.passagem().is_some_and(|p| p.lendo) || self.doc.texto_por_mostrar();
        }
        indexando || falta(self.doc.filter_status()) || falta(self.doc.search_status())
    }

    fn intervalo_de_conferencia(&self) -> Duration {
        match (self.ao_vivo, self.doc.em_rede()) {
            (_, false) if self.oculto => INTERVALO_PARADO,
            (_, true) if self.oculto => INTERVALO_NA_REDE,
            (AoVivo::Desligado, false) => INTERVALO_PARADO,
            (AoVivo::Desligado, true) => INTERVALO_NA_REDE,
            (_, false) => INTERVALO_AO_VIVO,
            (_, true) => INTERVALO_AO_VIVO_NA_REDE,
        }
    }

    /// Confere o arquivo no disco. Na rede, o resultado chega em uma chamada seguinte.
    fn conferir(&mut self) -> Option<io::Result<Mudanca>> {
        if let Some(espera) = &self.conferindo {
            let r = match espera.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Err(io::Error::other("a conferência parou")),
                Ok(r) => r,
            };
            self.conferindo = None;
            self.conferido = Some(Instant::now());
            return Some(r.map(|c| {
                self.doc.considerar(&c);
                c.mudanca
            }));
        }
        let intervalo = self.intervalo_de_conferencia();
        let acompanhando = self.ao_vivo != AoVivo::Desligado && !self.confirmando;
        if !self.doc.descansar(acompanhando) {
            return None;
        }
        if self.conferido.is_some_and(|t| t.elapsed() < intervalo) {
            return None;
        }
        self.conferido = Some(Instant::now());
        if !self.doc.em_rede() {
            return Some(self.doc.conferir());
        }
        let conferencia = self.doc.conferencia();
        let (envia, recebe) = channel();
        fio::iniciar(move || {
            let _ = envia.send(conferencia.executar());
        });
        self.conferindo = Some(recebe);
        None
    }

    /// Passa a mostrar o que foi acrescentado ao arquivo.
    fn crescer_ate(&mut self, tamanho: u64) -> io::Result<()> {
        self.novo = None;
        let topo = self.viewer.offset(&self.doc)?;
        let em_dia = !self.trabalhando();
        if self.doc.acompanhar_ate(tamanho)? {
            self.refazer_termos(topo)?;
        }
        // Poucas linhas são examinadas em instantes: melhor mostrá-las já contadas.
        let inicio = Instant::now();
        while em_dia && self.trabalhando() && inicio.elapsed() < ESPERA_DAS_NOVAS {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    fn navegar(&mut self, navs: Vec<Nav>) -> io::Result<()> {
        if navs.is_empty() {
            return Ok(());
        }
        self.doc.dar_prioridade();
        // Antes de unir os pedidos: subir e descer em seguida também pausa.
        if navs.iter().any(|n| n.sobe()) && self.viewer.tem_acima(&self.doc)? {
            self.pausar();
        }
        self.indo_ao_fim = false;
        for nav in coalesce(navs) {
            // O fim de um pacote só é conhecido quando a descompactação termina.
            if nav == Nav::End && self.doc.falta_texto() {
                self.indo_ao_fim = true;
                continue;
            }
            self.viewer.apply(&self.doc, nav)?;
        }
        // Perto do fim do que já foi lido, a tela precisa de mais texto, e não de prioridade.
        self.doc.preparar_adiante(self.viewer.offset(&self.doc)?);
        self.atual = None;
        Ok(())
    }

    fn pausar(&mut self) {
        if self.ao_vivo == AoVivo::Ligado {
            self.ao_vivo = AoVivo::Pausado;
            self.visto = self.doc.len();
        }
    }

    /// Mostra a linha em `pos`, e pausa se isso tirar a tela do fim.
    fn mostrar(&mut self, pos: u64, acima: u64) -> io::Result<()> {
        self.indo_ao_fim = false;
        self.viewer.mostrar(&self.doc, pos, acima)?;
        if !self.viewer.no_fim(&self.doc)? {
            self.pausar();
        }
        Ok(())
    }

    fn filtrar(&mut self, consulta: Option<Consulta>) -> io::Result<()> {
        if self.filtro.trocar(consulta, self.doc.encoding()) {
            let pos = self.viewer.offset(&self.doc)?;
            self.aplicar_filtro(pos)?;
        }
        Ok(())
    }

    fn aplicar_filtro(&mut self, pos: u64) -> io::Result<()> {
        self.formato = self.doc.reconhecido().data.or(self.formato);
        let algum = !self.periodo.vazio() || !self.campos.campos.vazios();
        let registro = self.formato.filter(|_| algum);
        let criterios = Criterios {
            textos: self.filtro.padrao.iter().cloned().collect(),
            registro: registro.map(|formato| {
                Arc::new(Registro {
                    formato,
                    de: self.periodo.de.map(|m| m.inicio()),
                    ate: self.periodo.ate.map(|m| m.fim()),
                    campos: self.campos.campos.clone(),
                })
            }),
        };
        let sim = !criterios.vazios();
        self.lia = None;
        self.topo_filtrado = pos;
        self.doc.filtrar(criterios);
        self.viewer.filtrar(&self.doc, sim, pos)
    }

    fn filtrar_periodo(&mut self, de: &str, ate: &str) -> io::Result<()> {
        let pos = self.viewer.offset(&self.doc)?;
        let dia = self.doc.data_em(pos)?;
        if self.periodo.escrever(de, ate, dia) {
            self.aplicar_filtro(pos)?;
        }
        Ok(())
    }

    fn filtrar_ultimos_minutos(&mut self, minutos: u32) -> io::Result<()> {
        let Some((_, ultima)) = self.doc.datas_extremas()? else {
            self.periodo.erro = Some("Não achei a data do fim do log.".into());
            return Ok(());
        };
        let de = Momento::no_segundo(ultima - i64::from(minutos) * 60_000);
        if self.periodo.trocar(Some(de), None) {
            self.refiltrar()?;
        }
        Ok(())
    }

    /// Troca um dos lados do período. O erro é uma mensagem pronta para a tela.
    fn mudar_periodo(&mut self, de: Option<i64>, ate: Option<i64>) -> io::Result<Option<String>> {
        let de = de.map(Momento::exato).or(self.periodo.de);
        let ate = ate.map(Momento::exato).or(self.periodo.ate);
        if self.periodo.trocar(de, ate) {
            self.refiltrar()?;
        }
        Ok(self.periodo.erro.clone())
    }

    fn refiltrar(&mut self) -> io::Result<()> {
        let pos = self.viewer.offset(&self.doc)?;
        self.aplicar_filtro(pos)
    }

    fn limpar_filtros(&mut self) -> io::Result<()> {
        self.filtro = Termo::default();
        self.periodo.trocar(None, None);
        self.campos.escrever(Default::default());
        self.refiltrar()
    }

    fn examinar_tudo(&mut self) -> io::Result<()> {
        let pos = self.viewer.offset(&self.doc)?;
        self.doc.examinar_tudo();
        self.viewer.mostrar(&self.doc, pos, 0)
    }

    /// Se o arquivo inteiro passou a ser lido, as linhas filtradas ganham outros números.
    fn manter_o_lugar(&mut self) -> io::Result<()> {
        let lia = self.doc.filter_status().map(|f| f.leitura);
        let recomecou = matches!(lia, Some(Lido::Desordem | Lido::FusoMuda));
        if recomecou && self.lia == Some(Lido::SoOPeriodo) {
            self.viewer.mostrar(&self.doc, self.topo_filtrado, 0)?;
        } else if lia == Some(Lido::SoOPeriodo) {
            self.topo_filtrado = self.viewer.offset(&self.doc)?;
        }
        self.lia = lia;
        Ok(())
    }

    fn filtros(&self) -> Vec<EmUso> {
        let texto = self.filtro.consulta.as_ref().map(|c| EmUso {
            curto: c.texto.clone(),
            inteiro: format!("Só aparecem as linhas com: {}", c.texto),
        });
        let texto = texto.into_iter().chain(self.periodo.em_uso());
        texto.chain(self.campos.em_uso()).collect()
    }

    fn vista_do_periodo(&self, nenhuma: bool) -> io::Result<VistaDoPeriodo> {
        let em_uso = self.periodo.em_uso();
        let log = if em_uso.is_some() && nenhuma {
            self.doc.datas_extremas()?
        } else {
            None
        };
        Ok(VistaDoPeriodo {
            em_uso,
            textos: self.periodo.textos(),
            revisao: self.periodo.revisao,
            erro: self.periodo.erro.clone(),
            log: log.map(|(de, ate)| [ate_o_minuto(de), ate_o_minuto(ate)]),
        })
    }

    fn buscar(&mut self, consulta: Option<Consulta>) {
        if self.busca.trocar(consulta, self.doc.encoding()) {
            self.atual = None;
            self.doc.set_search(self.busca.padrao.clone());
        }
    }

    /// Depois de trocar o documento ou a codificação, que descartam o filtro e a busca.
    fn refazer_termos(&mut self, pos: u64) -> io::Result<()> {
        let enc = self.doc.encoding();
        self.filtro.refazer(enc);
        self.busca.refazer(enc);
        self.doc.set_search(self.busca.padrao.clone());
        self.aplicar_filtro(pos)
    }

    fn saltar(&mut self, sentido: Sentido) -> io::Result<()> {
        if self.busca.erro.is_some() {
            return Ok(());
        }
        let topo = self.viewer.offset(&self.doc)?;
        let de = match sentido {
            Sentido::Proxima => self.atual.map_or(topo, |p| p + 1),
            Sentido::Anterior => self.atual.unwrap_or(topo),
        };
        self.sentido = sentido;
        self.doc.jump(de, sentido);
        Ok(())
    }

    fn linhas_novas(&self) -> io::Result<Option<u64>> {
        if self.ao_vivo == AoVivo::Desligado || self.visto >= self.doc.len() {
            return Ok(Some(0));
        }
        let (antes, agora) = match self.doc.filter_status() {
            Some(f) if f.terminou => (self.doc.filtered_at(self.visto)?, Some(f.total)),
            Some(_) => (None, None),
            None => (
                self.doc.lines_until(self.visto)?,
                self.doc.lines_until(self.doc.len())?,
            ),
        };
        Ok(antes.zip(agora).map(|(a, b)| b.saturating_sub(a)))
    }

    fn vista_do_pacote(&self) -> VistaDoPacote {
        let passagem = self.doc.passagem();
        VistaDoPacote {
            entrada: self.entrada.as_ref().map(|(_, nome)| nome.clone()),
            dano: self.doc.dano(),
            passagem: passagem.filter(|_| self.doc.falta_texto()),
            parece_texto: self.doc.parece_texto(),
            indo_ao_fim: self.indo_ao_fim,
        }
    }

    /// Do que ainda falta fazer.
    fn feito(&self) -> Option<f32> {
        if !self.trabalhando() {
            return None;
        }
        let falta = |a: Option<Andamento>| a.filter(|a| !a.terminou).map(|a| a.progresso);
        let passagem = self.doc.passagem().filter(|p| !p.terminou);
        Some(
            passagem
                .map(|p| p.progresso)
                .or_else(|| falta(self.doc.filter_status()))
                .or_else(|| falta(self.doc.search_status()))
                .unwrap_or_else(|| self.doc.progress()),
        )
    }

    fn resumo(&self) -> io::Result<Resumo> {
        let falhou = |a: Option<Andamento>| a.is_some_and(|a| a.erro.is_some());
        Ok(Resumo {
            feito: self.feito().map(porcento),
            linhas_novas: self.linhas_novas()?,
            atencao: self.mudou
                || self.doc.index_error().is_some()
                || self.doc.dano().is_some()
                || falhou(self.doc.filter_status())
                || falhou(self.doc.search_status()),
        })
    }

    fn vista(&self) -> io::Result<Vista> {
        // As contagens vêm antes das linhas: se terminarem no meio, a próxima tela corrige.
        let total = self.doc.line_count();
        let (filtro, busca) = (self.doc.filter_status(), self.doc.search_status());
        let Pagina { topo, fim, linhas } = self.viewer.pagina(&self.doc)?;
        let nenhuma = linhas.is_empty() && filtro.as_ref().is_some_and(|f| f.terminou);
        let destacar = |l: &Row| {
            let padrao = self.busca.padrao.as_ref();
            padrao.map_or_else(Vec::new, |p| p.destaques(&l.text))
        };
        Ok(Vista {
            caminho: self.caminho.clone(),
            geracao: self.geracao,
            versao: self.versao(),
            tamanho: self.doc.len(),
            codificacao: self.doc.encoding(),
            topo,
            topo_do_fim: fim,
            destaques: linhas.iter().map(destacar).collect(),
            linhas,
            atual: self.atual,
            total,
            progresso: self.doc.progress(),
            parada: !self.doc.indexando(),
            rede: self.doc.em_rede(),
            origem_na_rede: self.doc.origem_na_rede(),
            erro_do_indice: self.doc.index_error(),
            mudou: self.mudou,
            ha_novo: self.novo.is_some(),
            confirmando: self.confirmando,
            filtro,
            filtros: self.filtros(),
            tem_datas: self.doc.reconhecido().data.or(self.formato).is_some(),
            tem_campos: self.doc.reconhecido().campos || !self.campos.campos.vazios(),
            periodo: self.vista_do_periodo(nenhuma)?,
            campos: VistaDosCampos {
                em_uso: self.campos.em_uso(),
                textos: self.campos.textos.clone(),
                revisao: self.campos.revisao,
                erro: self.campos.erro.clone(),
            },
            busca,
            erro_do_filtro: self.filtro.erro.clone(),
            erro_da_busca: self.busca.erro.clone(),
            procurando: self.doc.jump_pending(),
            ao_vivo: self.ao_vivo,
            linhas_novas: self.linhas_novas()?,
            copiando: self.doc.copiando(),
            pacote: self.doc.em_pacote().then(|| self.vista_do_pacote()),
            edicao: self.vista_da_edicao()?,
        })
    }
}

struct Trabalho<A, F> {
    abrir: A,
    avisar: F,
    tela: Arc<Mutex<Tela>>,
    #[cfg(test)]
    copiado: Arc<Mutex<Option<String>>>,
    aberto: Option<Aberto>,
    /// O pacote cuja lista está na tela.
    pacote: Option<Arc<Pacote>>,
    /// Se a lista terminar com um arquivo só, ele abre sem ninguém escolher.
    abre_o_unico: bool,
    /// Uma extração que espera alguém concordar.
    a_confirmar: Option<(Arc<Pacote>, usize)>,
    gravador: Gravador,
    visiveis: usize,
    geracao: u64,
    /// Na última rodada, índice, filtro ou busca ainda não tinham terminado.
    trabalhava: bool,
    oculta: bool,
}

impl<A: Fn(&Path) -> io::Result<Conteudo>, F: Fn()> Trabalho<A, F> {
    fn novo(abrir: A, avisar: F) -> Self {
        Self {
            abrir,
            avisar,
            tela: Arc::default(),
            #[cfg(test)]
            copiado: Arc::default(),
            aberto: None,
            pacote: None,
            abre_o_unico: false,
            a_confirmar: None,
            gravador: Gravador::default(),
            visiveis: 50,
            geracao: 0,
            trabalhava: false,
            oculta: false,
        }
    }

    /// Quanto esperar por um pedido antes de olhar de novo o que mudou.
    fn espera(&self) -> Duration {
        let espera = self.espera_da_leitura();
        if self.gravador.andando().is_some() {
            return espera.min(INTERVALO_TRABALHANDO);
        }
        let da_edicao = self.aberto.as_ref().and_then(Aberto::espera_da_edicao);
        da_edicao.map_or(espera, |e| e.min(espera))
    }

    fn espera_da_leitura(&self) -> Duration {
        match &self.aberto {
            Some(a) if a.doc.copiando().is_some() => INTERVALO_PROCURANDO,
            _ if self.oculta && self.trabalhava => INTERVALO_OCULTA,
            // Procurar em um pacote espera a descompactação, que demora mais que isto.
            Some(a) if a.conferindo.is_some() || a.doc.jump_pending() && !a.doc.falta_texto() => {
                INTERVALO_PROCURANDO
            }
            _ if self.trabalhava => INTERVALO_TRABALHANDO,
            Some(a) if a.doc.descansa() => a.intervalo_de_conferencia().min(INTERVALO_DO_DESCANSO),
            Some(a) => a.intervalo_de_conferencia(),
            None => INTERVALO_PARADO,
        }
    }

    fn executar(mut self, recebe: &Receiver<(Instant, Pedido)>) {
        loop {
            let mut pedidos = match recebe.recv_timeout(self.espera()) {
                Ok(p) => vec![p],
                Err(RecvTimeoutError::Timeout) => Vec::new(),
                Err(RecvTimeoutError::Disconnected) => return,
            };
            pedidos.extend(recebe.try_iter());
            // O pedido mais antigo de rolagem mede quanto a pessoa esperou.
            let rolagem = pedidos
                .iter()
                .find(|(_, p)| matches!(p, Pedido::Navegar(_)));
            let rolagem = rolagem.map(|(quando, _)| (*quando, quando.elapsed()));
            let pedidos: Vec<Pedido> = pedidos.into_iter().map(|(_, p)| p).collect();

            let novidade_na_tela = !pedidos.is_empty();
            let mut publicar = self.trabalhava || novidade_na_tela;
            let r = self.atender(pedidos).and_then(|()| {
                self.ajustar();
                self.acompanhar()
            });
            match r {
                Ok(novidade) => publicar |= novidade,
                Err(e) => {
                    publicar = true;
                    self.trabalhava = self.aberto.as_ref().is_some_and(Aberto::trabalhando)
                        || self.lista_andando();
                    self.erro_de_leitura(&e);
                }
            }
            // Mesmo depois de um erro de leitura, que não tem a ver com a gravação.
            let gravou = self.gravador.acompanhar() | self.acompanhar_salvar();
            self.mostrar_gravacao();
            self.mostrar_edicao();
            if publicar || self.trabalhava || gravou {
                self.publicar(novidade_na_tela || gravou);
            }
            if let Some((quando, espera)) = rolagem {
                diagnostico::anotar("rolagem", 0, espera, quando.elapsed());
            }
        }
    }

    fn mostrar_gravacao(&self) {
        let estado = self.gravador.estado.clone();
        travar(&self.tela).gravacao = estado;
    }

    fn erro_de_leitura(&self, e: &io::Error) {
        travar(&self.tela).erro = Some(format!("Não foi possível ler o arquivo: {e}"));
    }

    fn avisar_na_tela(&self, aviso: Option<String>) {
        let mut tela = travar(&self.tela);
        tela.aviso = aviso;
        tela.oferta = None;
    }

    /// Quem trocou de documento ou de lista não precisa saber se a aba aparece.
    fn ajustar(&mut self) {
        if let Some(a) = &mut self.aberto {
            // De volta à tela, vale conferir logo.
            if a.oculto && !self.oculta {
                a.conferido = None;
            }
            if a.oculto || self.oculta {
                a.doc.ocultar(self.oculta);
            }
            a.oculto = self.oculta;
        }
        if let Some(p) = &self.pacote {
            p.ocultar(self.oculta);
        }
    }

    /// Sem aparecer, só vale redesenhar a janela quando o resumo muda ou quando `avisar`.
    fn publicar(&self, avisar: bool) {
        let mut resumo = Resumo::default();
        if let Some(a) = &self.aberto {
            // A leitura do disco acontece antes de travar a tela.
            match a.resumo() {
                Ok(r) => resumo = r,
                Err(e) => self.erro_de_leitura(&e),
            }
            // A primeira tela diz que o arquivo abriu.
            let outra = {
                let tela = travar(&self.tela);
                tela.vista.as_ref().is_none_or(|v| v.geracao != a.geracao)
            };
            if !self.oculta || outra {
                match a.vista() {
                    Ok(v) => travar(&self.tela).vista = Some(Arc::new(v)),
                    Err(e) => self.erro_de_leitura(&e),
                }
            }
        }
        let salvando = self.aberto.as_ref().and_then(Aberto::salvando_em);
        resumo.feito = salvando.or(self.gravador.andando()).or(resumo.feito);
        let antes = {
            let mut tela = travar(&self.tela);
            // Só agora: antes de haver uma tela, a aba pareceria vazia.
            tela.abrindo = false;
            std::mem::replace(&mut tela.resumo, resumo)
        };
        if !self.oculta || avisar || antes != resumo {
            (self.avisar)();
        }
    }

    /// O que acontece sem ninguém pedir: o arquivo cresce ou é trocado, o filtro avança e a
    /// busca encontra. Devolve `true` se há novidade para mostrar.
    fn acompanhar(&mut self) -> io::Result<bool> {
        let mut novidade = self.acompanhar_lista();
        novidade |= self.conferir_arquivo()?;
        novidade |= self.acompanhar_copia();
        let lista_andando = self.lista_andando();
        let Some(a) = &mut self.aberto else {
            self.trabalhava = lista_andando;
            return Ok(novidade);
        };
        if a.doc.falta_texto() {
            let antes = a.doc.len();
            a.doc.acompanhar()?;
            novidade |= a.doc.len() > antes;
        }
        if a.indo_ao_fim && !a.doc.falta_texto() {
            a.viewer.apply(&a.doc, Nav::End)?;
            a.indo_ao_fim = false;
            novidade = true;
        }
        a.buscar_no_que_mudou();
        // Antes de atualizar a tela: se o filtro terminar daqui em diante, haverá outra rodada.
        self.trabalhava = a.trabalhando() || lista_andando;
        a.manter_o_lugar()?;
        if !a.oculto {
            a.viewer.atualizar(&a.doc)?;
            if a.ao_vivo == AoVivo::Ligado {
                a.viewer.apply(&a.doc, Nav::End)?;
            }
        }
        let aviso = match a.doc.jump_result() {
            None => None,
            Some(salto) => {
                novidade = true;
                match salto {
                    Salto::Achou {
                        posicao,
                        deu_a_volta,
                    } => {
                        let pagina = a.viewer.pagina(&a.doc)?;
                        let mut na_tela = pagina.linhas.iter();
                        if !na_tela.any(|l| l.offset == posicao) {
                            a.mostrar(posicao, a.viewer.visiveis() as u64 / 3)?;
                        }
                        a.atual = Some(posicao);
                        a.levar_o_cursor(posicao);
                        deu_a_volta.then(|| {
                            if a.sentido == Sentido::Proxima {
                                "A busca chegou ao fim e continuou do início.".into()
                            } else {
                                "A busca chegou ao início e continuou do fim.".into()
                            }
                        })
                    }
                    Salto::NaoAchou => Some("Nenhuma linha encontrada.".into()),
                    Salto::Erro(e) => return Err(io::Error::other(e)),
                }
            }
        };
        // O que chega a uma aba que não aparece ainda não foi visto.
        if !a.oculto && (a.ao_vivo == AoVivo::Ligado || a.viewer.no_fim(&a.doc)?) {
            a.visto = a.doc.len();
        }
        if aviso.is_some() {
            self.avisar_na_tela(aviso);
        }
        Ok(novidade)
    }

    #[cfg(not(test))]
    fn colocar(&self, texto: Texto) -> io::Result<()> {
        texto.colocar()
    }

    /// Os testes nunca tocam na área de transferência de quem os roda.
    #[cfg(test)]
    fn colocar(&self, texto: Texto) -> io::Result<()> {
        *travar(&self.copiado) = Some(texto.to_string());
        Ok(())
    }

    /// Devolve `true` se há novidade para mostrar.
    fn acompanhar_copia(&mut self) -> bool {
        let Some(a) = &mut self.aberto else {
            return false;
        };
        let resultado = a.doc.copiado();
        let feito = a.doc.copiando().map(porcento);
        let mudou = std::mem::replace(&mut a.copiando, feito) != feito;
        let Some(resultado) = resultado else {
            return mudou;
        };
        let mut chegou = false;
        let aviso = match resultado {
            Copiado::Cancelado => None,
            // Reescrito durante a leitura: o texto pode misturar os dois.
            Copiado::Texto { .. } if !a.pode_copiar() => Some(OUTRO_TEXTO.into()),
            Copiado::Texto { texto, .. } if texto.is_empty() => {
                Some("Não há linhas filtradas na seleção. Nada foi copiado.".into())
            }
            Copiado::Texto {
                texto,
                bytes,
                nulos,
            } => {
                let aviso = match nulos {
                    0 if bytes < COPIA_GRANDE => None,
                    0 => Some(format!(
                        "Seleção copiada ({}).",
                        tamanho_legivel(bytes as u64)
                    )),
                    1 => Some("Copiado. Um caractere nulo virou espaço.".into()),
                    n => Some(format!(
                        "Copiado. {} caracteres nulos viraram espaços.",
                        milhar(n)
                    )),
                };
                match self.colocar(texto) {
                    Ok(()) => {
                        chegou = true;
                        aviso
                    }
                    Err(_) => {
                        travar(&self.tela).erro = Some(AREA_OCUPADA.into());
                        None
                    }
                }
            }
            Copiado::Grande => Some(format!(
                "A seleção passa de {}. Nada foi copiado; selecione um trecho menor.",
                tamanho_legivel(LIMITE as u64)
            )),
            Copiado::FiltroIncompleto => Some(
                "O filtro ainda não examinou toda a seleção. Nada foi copiado; tente de novo \
                 quando ele terminar."
                    .into(),
            ),
            Copiado::Erro(e) => {
                travar(&self.tela).erro = Some(format!("Não foi possível copiar: {e}"));
                None
            }
        };
        self.avisar_na_tela(aviso);
        self.terminar_recorte(chegou);
        true
    }

    fn lista_andando(&self) -> bool {
        let p = self.pacote.as_ref();
        p.is_some_and(|p| p.andamento_da_lista().andando)
    }

    /// Devolve `true` se a lista na tela mudou.
    fn acompanhar_lista(&mut self) -> bool {
        let Some(p) = &self.pacote else {
            return false;
        };
        let andamento = p.andamento_da_lista();
        let abrir = andamento.completa && std::mem::take(&mut self.abre_o_unico);
        let unica = p.unica().filter(|_| abrir);
        let mudou = {
            let mut tela = travar(&self.tela);
            let antes = std::mem::replace(&mut tela.andamento_da_lista, andamento.clone());
            antes != andamento
        };
        if let Some(i) = unica {
            self.escolher(i);
        }
        mudou
    }

    fn conferir_arquivo(&mut self) -> io::Result<bool> {
        let Some(a) = &mut self.aberto else {
            return Ok(false);
        };
        let Some(conferido) = a.conferir() else {
            return Ok(false);
        };
        let (cresceu, falhou) = match conferido {
            Ok(Mudanca::Nenhuma) => (None, false),
            Ok(Mudanca::Cresceu { de, para }) if a.editando() => {
                return Ok(a.cresceu_na_edicao(para - de));
            }
            // Um pacote que cresce passa a ser outro: o que vale fica no fim.
            Ok(Mudanca::Cresceu { para, .. }) if !a.doc.em_pacote() => (Some(para), false),
            Ok(m) => {
                a.outro_texto |= a.vira_outro_texto(&m);
                a.trocado = true;
                (None, false)
            }
            Err(_) => (None, true),
        };
        let mudou = std::mem::replace(&mut a.mudou, a.trocado || falhou) != a.mudou;
        if a.trocado {
            // Se o arquivo novo ainda não abre, a faixa fica e a próxima conferência tenta.
            if a.ao_vivo == AoVivo::Ligado && self.reabrir().is_ok() {
                self.avisar_na_tela(Some(
                    "O arquivo de log foi trocado. O novo está aberto.".into(),
                ));
                return Ok(true);
            }
            return Ok(mudou);
        }
        // A conferência só vale como confirmação com o arquivo já esquecido pelo Windows.
        let confirmou = !falhou && a.confirmando && !a.doc.aberto();
        if confirmou {
            a.confirmando = false;
        }
        let Some(tamanho) = cresceu else {
            return Ok(mudou | confirmou);
        };
        if a.ao_vivo == AoVivo::Desligado && !confirmou {
            return Ok(a.novo.replace(tamanho).is_none() | mudou);
        }
        a.crescer_ate(tamanho)?;
        Ok(true)
    }

    /// Abre de novo o mesmo caminho, com o filtro, a busca e o modo ao vivo que estavam em uso.
    fn reabrir(&mut self) -> io::Result<()> {
        let Some(a) = &mut self.aberto else {
            return Ok(());
        };
        // O arquivo antigo pode não ser mais legível.
        let topo = a.viewer.offset(&a.doc).unwrap_or(0);
        let numerava = a.doc.indexando();
        let quente = a.doc.quente();
        let mudaram = || io::Error::other("os arquivos do pacote mudaram; abra-o de novo");
        (a.doc, a.pacote) = match (self.abrir)(&a.caminho)? {
            Conteudo::Texto(d) => (*d, None),
            Conteudo::Lista(p) => {
                let i = match &a.entrada {
                    Some((i, nome)) => {
                        p.procurar(*i, ESPERA_DA_ENTRADA);
                        let e = p.entradas();
                        let mesma = e.get(*i).is_some_and(|e| e.nome == *nome);
                        mesma.then_some(*i)
                    }
                    None => {
                        p.esperar_lista(ESPERA_DA_ENTRADA, |_| false);
                        p.unica()
                    }
                };
                let i = i.ok_or_else(mudaram)?;
                if let Some(mut q) = p.preparo(i)? {
                    q.livre = q.livre.saturating_add(a.doc.no_temporario());
                    let aceita = a.aceito.as_ref().is_some_and(|s| q.memoria <= s.memoria);
                    if q.pergunta() && !aceita {
                        return Err(mudaram());
                    }
                    if q.falta() == 0 {
                        // O temporário e a memória de antes são liberados primeiro.
                        a.doc = Document::from_source(Arc::new(MemSource(Vec::new())), None)?;
                    }
                }
                let doc = match &a.aceito {
                    Some(q) => p.abrir_confirmado(i, q),
                    None => p.abrir(i),
                };
                let doc = match doc {
                    Err(e) if !a.doc.em_pacote() => {
                        self.aberto = None;
                        travar(&self.tela).vista = None;
                        return Err(e);
                    }
                    r => r?,
                };
                (doc, p.demora_para_listar().then(|| Arc::from(p)))
            }
        };
        a.indo_ao_fim = false;
        a.conferindo = None;
        a.edicao = None;
        if a.doc.em_rede() && numerava {
            a.doc.resume_indexing();
        }
        if let Some(enc) = a.codificacao {
            a.doc.set_encoding(enc);
        }
        a.trocado = false;
        a.novo = None;
        a.confirmando = quente;
        a.outro_texto = false;
        a.reaberturas += 1;
        a.mudou = false;
        a.atual = None;
        a.visto = a.doc.len();
        a.viewer = Viewer::novo(self.visiveis);
        a.refazer_termos(topo)
    }

    fn atender(&mut self, mut pedidos: Vec<Pedido>) -> io::Result<()> {
        // Abrir outro arquivo torna inúteis os pedidos sobre o anterior.
        let abre = |p: &Pedido| matches!(p, Pedido::Abrir(_) | Pedido::EscolherEntrada(_));
        if let Some(i) = pedidos.iter().rposition(abre) {
            let mut n = 0;
            pedidos.retain(|p| {
                n += 1;
                let desta_aba = matches!(
                    p,
                    Pedido::Visiveis(_)
                        | Pedido::Ocultar(_)
                        | Pedido::Gravar(..)
                        | Pedido::ConfirmarGravacao
                        | Pedido::GravarComo(_)
                        | Pedido::CancelarGravacao
                        | Pedido::DispensarGravacao
                );
                n > i || desta_aba
            });
        }
        // Ao digitar rápido, só o último termo interessa.
        let vazio = Pedido::Periodo(String::new(), String::new());
        let sem_campos = Pedido::Campos(Default::default());
        let tipos = [
            Pedido::Filtrar(None),
            Pedido::Buscar(None),
            vazio,
            sem_campos,
        ];
        for tipo in tipos.map(|p| discriminant(&p)) {
            let ultimo = pedidos.iter().rposition(|p| discriminant(p) == tipo);
            let mut n = 0;
            pedidos.retain(|p| {
                n += 1;
                Some(n - 1) == ultimo || discriminant(p) != tipo
            });
        }
        let mut navegar = Vec::new();
        // Um erro de leitura não pode descartar o que alguém digitou em seguida.
        let mut resultado = Ok(());
        for pedido in pedidos {
            if let Pedido::Navegar(nav) = pedido {
                navegar.push(nav);
                continue;
            }
            resultado = resultado.and(self.navegar(&mut navegar));
            resultado = resultado.and(self.atender_um(pedido));
        }
        resultado.and(self.navegar(&mut navegar))
    }

    fn navegar(&mut self, pendentes: &mut Vec<Nav>) -> io::Result<()> {
        let pendentes = std::mem::take(pendentes);
        let Some(a) = &mut self.aberto else {
            return Ok(());
        };
        let andou = !pendentes.is_empty();
        a.navegar(pendentes)?;
        let oferecia = travar(&self.tela).oferta == Some(Oferta::LerAteOFim);
        // Pela rede, ninguém baixa o pacote inteiro só por apertar uma tecla.
        if a.indo_ao_fim && !a.doc.indexando() {
            let aviso = if a.doc.em_rede() {
                "Para ir ao fim, é preciso baixar o resto do pacote pela rede, e isso pode demorar."
            } else {
                "Para ir ao fim, é preciso ler o resto do pacote."
            };
            travar(&self.tela).aviso = Some(aviso.into());
            travar(&self.tela).oferta = Some(Oferta::LerAteOFim);
        } else if andou && oferecia {
            self.avisar_na_tela(None);
        }
        Ok(())
    }

    fn atender_um(&mut self, pedido: Pedido) -> io::Result<()> {
        match pedido {
            Pedido::Visiveis(n) => self.visiveis = n,
            Pedido::Ocultar(sim) => {
                self.oculta = sim;
                return Ok(());
            }
            Pedido::Abrir(caminho) => {
                travar(&self.tela).abrindo = true;
                (self.avisar)();
                self.abrir_outro(caminho);
                return Ok(());
            }
            Pedido::EscolherEntrada(i) => {
                self.escolher(i);
                return Ok(());
            }
            Pedido::ContinuarLista | Pedido::PararLista => {
                if let Some(p) = &self.pacote {
                    if matches!(pedido, Pedido::ContinuarLista) {
                        p.continuar_lista();
                    } else {
                        p.parar_lista();
                    }
                }
                return Ok(());
            }
            Pedido::GravarComo(caminho) => {
                self.gravador.usar_nome(&caminho);
                return Ok(());
            }
            Pedido::CancelarGravacao => {
                self.gravador.cancelar();
                return Ok(());
            }
            Pedido::PermitirEdicao(marcado) => return self.permitir_edicao(marcado),
            Pedido::EncerrarEdicao => return self.encerrar_edicao(),
            Pedido::Editar(comando, seq) => {
                self.comandar(comando, seq);
                return Ok(());
            }
            Pedido::ConfirmarSalvar => {
                self.confirmar_salvar();
                return Ok(());
            }
            Pedido::CancelarSalvar => {
                self.cancelar_salvar();
                return Ok(());
            }
            Pedido::DispensarGravacao => {
                self.gravador.dispensar();
                return Ok(());
            }
            Pedido::Descompactar => {
                if let Some((p, i)) = self.a_confirmar.take() {
                    let pergunta = travar(&self.tela).pergunta.take();
                    self.abrir_entrada(p, i, pergunta.map(|q| q.preparo.clone()));
                }
                return Ok(());
            }
            Pedido::NaoDescompactar => {
                self.a_confirmar = None;
                travar(&self.tela).pergunta = None;
                return Ok(());
            }
            Pedido::CancelarDescompactacao => {
                self.cancelar_descompactacao();
                return Ok(());
            }
            Pedido::FecharLista => {
                self.pacote = None;
                travar(&self.tela).lista = None;
                return Ok(());
            }
            Pedido::Recarregar => {
                match self.reabrir() {
                    Ok(()) => *travar(&self.tela) = self.tela_limpa(),
                    Err(e) => self.erro_ao_abrir(&e),
                }
                return Ok(());
            }
            _ => {}
        }
        let Some(a) = &mut self.aberto else {
            if matches!(pedido, Pedido::Gravar(..) | Pedido::ConfirmarGravacao) {
                self.gravador.sem_texto();
            }
            return Ok(());
        };
        match pedido {
            Pedido::Visiveis(n) => a.viewer.resize(&a.doc, n)?,
            Pedido::Codificacao(_) if a.editando() => {
                let aviso = "Termine a edição para trocar a codificação.";
                self.avisar_na_tela(Some(aviso.into()));
            }
            Pedido::Codificacao(enc) => {
                let topo = a.viewer.offset(&a.doc)?;
                a.codificacao = Some(enc);
                a.doc.set_encoding(enc);
                a.atual = None;
                a.refazer_termos(topo)?;
            }
            Pedido::MostrarNovo => {
                if let Some(tamanho) = a.novo.filter(|_| !a.editando()) {
                    a.crescer_ate(tamanho)?;
                }
            }
            Pedido::PararIndexacao => a.doc.cancel_indexing(),
            Pedido::CancelarIda => a.indo_ao_fim = false,
            Pedido::CancelarCopia => a.doc.cancelar_copia(),
            Pedido::PausarAoVivo => a.pausar(),
            Pedido::Gravar(caminho, pedida) => {
                let versoes = (pedida, a.versao());
                let ao_vivo = a.ao_vivo != AoVivo::Desligado;
                self.gravador.pedir(&a.doc, versoes, &caminho, ao_vivo);
            }
            Pedido::ConfirmarGravacao => {
                let ao_vivo = a.ao_vivo != AoVivo::Desligado;
                self.gravador.confirmar(&a.doc, a.versao(), ao_vivo);
            }
            Pedido::Copiar(faixa, versao) => {
                if versao != a.versao() || !a.copiar_da_tela() {
                    return Ok(());
                }
                let aviso = if a.e_outro_texto() {
                    Some(OUTRO_TEXTO.into())
                } else {
                    a.doc.copiar(faixa);
                    None
                };
                self.avisar_na_tela(aviso);
            }
            Pedido::ListarPacote => {
                let caminho = a.caminho.clone();
                match a.pacote.clone().filter(|_| !a.mudou) {
                    Some(p) => self.mostrar_lista(p),
                    None => self.listar(&caminho),
                }
            }
            Pedido::ContinuarIndexacao => {
                a.doc.resume_indexing();
                if travar(&self.tela).oferta.is_some() {
                    self.avisar_na_tela(None);
                }
            }
            Pedido::Filtrar(c) => a.filtrar(c)?,
            Pedido::Periodo(de, ate) => a.filtrar_periodo(&de, &ate)?,
            Pedido::UltimosMinutos(_) if a.doc.falta_texto() => {
                let oferta = (!a.doc.indexando()).then_some(Oferta::LerAteOFim);
                let mut tela = travar(&self.tela);
                tela.aviso = Some("O fim do log ainda não foi lido.".into());
                tela.oferta = oferta;
            }
            Pedido::UltimosMinutos(n) => a.filtrar_ultimos_minutos(n)?,
            Pedido::ComecarEm(t) => {
                let erro = a.mudar_periodo(Some(t), None)?;
                self.avisar_na_tela(erro);
            }
            Pedido::TerminarEm(t) => {
                let erro = a.mudar_periodo(None, Some(t))?;
                self.avisar_na_tela(erro);
            }
            Pedido::Campos(textos) => {
                if a.campos.escrever(textos) {
                    a.refiltrar()?;
                }
            }
            Pedido::Campo(qual, valor) => {
                if a.campos.trocar(qual, valor) {
                    a.refiltrar()?;
                }
            }
            Pedido::LerCabecalho(pos, versao) => {
                let certo = versao == a.versao() && !a.e_outro_texto();
                let cabecalho = if certo {
                    a.doc.cabecalho_em(pos)?
                } else {
                    None
                };
                travar(&self.tela).cabecalho = Some((pos, versao, cabecalho));
            }
            Pedido::LimparFiltros => a.limpar_filtros()?,
            Pedido::ExaminarTudo => a.examinar_tudo()?,
            Pedido::Buscar(c) => {
                a.buscar(c);
                self.avisar_na_tela(None);
            }
            Pedido::Proxima | Pedido::Anterior => {
                let proxima = matches!(pedido, Pedido::Proxima);
                a.saltar(if proxima {
                    Sentido::Proxima
                } else {
                    Sentido::Anterior
                })?;
                self.avisar_na_tela(None);
            }
            // O texto de um pacote não cresce.
            Pedido::AoVivo(_) if a.doc.em_pacote() => {}
            Pedido::AoVivo(_) if a.editando() => {
                let aviso = "Termine a edição para acompanhar o arquivo ao vivo.";
                self.avisar_na_tela(Some(aviso.into()));
            }
            Pedido::AoVivo(true) => {
                a.ao_vivo = AoVivo::Ligado;
                a.conferido = None; // busca já o que chegou
                if let Some(tamanho) = a.novo {
                    a.crescer_ate(tamanho)?;
                }
            }
            Pedido::AoVivo(false) => a.ao_vivo = AoVivo::Desligado,
            Pedido::IrParaLinha(n) => {
                let mut oferta = None;
                let aviso = match a.doc.find_line(n.saturating_sub(1))? {
                    LineLookup::Found(pos) => {
                        a.atual = None;
                        a.mostrar(pos, 0)?;
                        a.levar_o_cursor(pos);
                        None
                    }
                    LineLookup::NotIndexedYet
                        if a.doc.em_rede() && a.doc.falta_texto() && !a.doc.indexando() =>
                    {
                        oferta = Some(Oferta::LerAteOFim);
                        Some(
                            "Essa linha ainda não foi lida. Para chegar a ela, é preciso baixar o \
                             resto do pacote pela rede, e isso pode demorar."
                                .into(),
                        )
                    }
                    LineLookup::NotIndexedYet if a.doc.falta_texto() => Some(format!(
                        "Essa linha ainda não foi descompactada ({}%).",
                        porcento(a.doc.passagem().map_or(0.0, |p| p.progresso))
                    )),
                    LineLookup::NotIndexedYet if a.doc.em_rede() && !a.doc.indexando() => {
                        oferta = Some(Oferta::Numerar);
                        Some(
                            "Para ir a uma linha pelo número, é preciso numerar as linhas. \
                             Isso lê o arquivo inteiro pela rede e pode demorar."
                                .into(),
                        )
                    }
                    LineLookup::NotIndexedYet => Some(format!(
                        "Essa linha ainda não foi indexada ({}%).",
                        porcento(a.doc.progress())
                    )),
                    LineLookup::OutOfRange => Some(match a.doc.line_count().0 {
                        1 => "O arquivo tem 1 linha.".into(),
                        n => format!("O arquivo tem {} linhas.", milhar(n)),
                    }),
                };
                self.avisar_na_tela(aviso);
                travar(&self.tela).oferta = oferta;
            }
            Pedido::Abrir(_)
            | Pedido::Recarregar
            | Pedido::Navegar(_)
            | Pedido::EscolherEntrada(_)
            | Pedido::ContinuarLista
            | Pedido::PararLista
            | Pedido::Descompactar
            | Pedido::NaoDescompactar
            | Pedido::CancelarDescompactacao
            | Pedido::GravarComo(_)
            | Pedido::CancelarGravacao
            | Pedido::DispensarGravacao
            | Pedido::FecharLista
            | Pedido::PermitirEdicao(_)
            | Pedido::EncerrarEdicao
            | Pedido::Editar(..)
            | Pedido::ConfirmarSalvar
            | Pedido::CancelarSalvar
            | Pedido::Ocultar(_) => {}
        }
        Ok(())
    }

    /// A tela atual, sem mensagens.
    fn tela_limpa(&self) -> Tela {
        let atual = travar(&self.tela);
        Tela {
            vista: atual.vista.clone(),
            abrindo: atual.abrindo,
            gravacao: atual.gravacao.clone(),
            edicao: atual.edicao,
            salvar: atual.salvar.clone(),
            ..Default::default()
        }
    }

    fn abrir_outro(&mut self, caminho: PathBuf) {
        self.a_confirmar = None;
        travar(&self.tela).pergunta = None;
        match (self.abrir)(&caminho) {
            Ok(Conteudo::Texto(doc)) => self.mostrar_aberto(caminho, *doc, None),
            Ok(Conteudo::Lista(p)) => {
                // Um só, e mesmo assim em lista: é preciso extrair.
                if let Some(i) = p.unica() {
                    self.abrir_entrada(Arc::from(p), i, None);
                    return;
                }
                self.abre_o_unico = !p.andamento_da_lista().completa;
                self.mostrar_lista(Arc::from(p));
            }
            Err(e) => self.erro_ao_abrir_caminho(&caminho, &e),
        }
    }

    fn mostrar_aberto(
        &mut self,
        caminho: PathBuf,
        doc: Document,
        entrada: Option<(usize, String)>,
    ) {
        self.geracao += 1;
        self.pacote = None;
        self.aberto = Some(Aberto::novo(
            caminho,
            self.geracao,
            doc,
            entrada,
            self.visiveis,
        ));
        let limpa = self.tela_limpa();
        *travar(&self.tela) = limpa;
    }

    fn mostrar_lista(&mut self, p: Arc<Pacote>) {
        let lista = Lista {
            caminho: p.caminho().to_owned(),
            rede: p.em_rede(),
            entradas: p.entradas_compartilhadas(),
        };
        let mut tela = self.tela_limpa();
        tela.andamento_da_lista = p.andamento_da_lista();
        self.pacote = Some(p);
        tela.lista = Some(Arc::new(lista));
        *travar(&self.tela) = tela;
    }

    /// Lê a lista de novo. Se isso é rápido, ela não fica na memória com um arquivo aberto.
    fn listar(&mut self, caminho: &Path) {
        match (self.abrir)(caminho) {
            Ok(Conteudo::Lista(p)) => self.mostrar_lista(Arc::from(p)),
            Ok(Conteudo::Texto(_)) => {
                self.avisar_na_tela(Some("Agora o pacote só tem um arquivo.".into()));
            }
            Err(e) => self.erro_ao_abrir_caminho(caminho, &e),
        }
    }

    fn escolher(&mut self, i: usize) {
        let Some(p) = self.pacote.clone() else {
            return;
        };
        self.abre_o_unico = false;
        self.abrir_entrada(p, i, None);
    }

    /// Abre um arquivo do pacote, ou pergunta antes, se a extração exigir muito. `aceito` é o que
    /// a pessoa viu ao concordar.
    fn abrir_entrada(&mut self, p: Arc<Pacote>, i: usize, aceito: Option<Preparo>) {
        let caminho = p.caminho().to_owned();
        let nome = p.entradas().get(i).map(|e| e.nome.clone());
        let nome = nome.unwrap_or_default();
        let aberto = p.preparo(i).and_then(|mut preparo| {
            if let Some(q) = &mut preparo {
                // O temporário que está aberto vai dar lugar a este.
                let a_liberar = self.aberto.as_ref().map_or(0, |a| a.doc.no_temporario());
                q.livre = q.livre.saturating_add(a_liberar);
                if q.falta() == 0 && q.pergunta() && aceito.is_none() {
                    return Ok(None);
                }
                if q.falta() == 0 && self.aberto.as_ref().is_some_and(Aberto::extraido) {
                    // Duas extrações juntas usariam o dobro de memória e de disco.
                    self.aberto = None;
                }
            }
            let doc = match &aceito {
                Some(q) => p.abrir_confirmado(i, q),
                None => p.abrir(i),
            }?;
            Ok(Some((doc, preparo.is_some())))
        });
        match aberto {
            Ok(Some((doc, extraido))) => {
                let so_ele = extraido && p.unica().is_some();
                self.mostrar_aberto(caminho, doc, (!so_ele).then_some((i, nome)));
                if let Some(a) = &mut self.aberto {
                    a.aceito = aceito;
                    a.pacote = p.demora_para_listar().then_some(p);
                }
            }
            Ok(None) => {
                let Ok(Some(preparo)) = p.preparo(i) else {
                    return;
                };
                let pergunta = Some(Arc::new(Pergunta { nome, preparo }));
                self.a_confirmar = Some((p, i));
                travar(&self.tela).pergunta = pergunta;
            }
            // Se havia uma lista, ela continua na tela, para escolher outro.
            Err(e) => {
                let mut tela = travar(&self.tela);
                if self.aberto.is_none() {
                    tela.vista = None;
                }
                tela.erro = Some(format!("Não foi possível abrir {nome}: {e}"));
            }
        }
    }

    /// Sem a descompactação não há texto: volta à lista ou à janela vazia.
    fn cancelar_descompactacao(&mut self) {
        let andando = |a: &mut Aberto| a.extraido() && a.doc.falta_texto();
        let Some(a) = self.aberto.take_if(andando) else {
            return;
        };
        let (caminho, tinha_lista) = (a.caminho.clone(), a.entrada.is_some());
        // Sem o resto do texto, a gravação dele também não termina.
        self.gravador.cancelar_se_for(a.geracao);
        drop(a); // para a descompactação e apaga o temporário
        {
            let mut tela = travar(&self.tela);
            let gravacao = tela.gravacao.take();
            *tela = Tela {
                gravacao,
                ..Tela::default()
            };
        }
        if tinha_lista {
            self.listar(&caminho);
        }
        let mut tela = travar(&self.tela);
        if tela.erro.is_none() {
            tela.aviso = Some("Descompactação cancelada. O arquivo temporário foi apagado.".into());
        }
    }

    fn erro_ao_abrir(&self, e: &io::Error) {
        if let Some(a) = &self.aberto {
            self.erro_ao_abrir_caminho(&a.caminho, e);
        }
    }

    fn erro_ao_abrir_caminho(&self, caminho: &Path, e: &io::Error) {
        let nome = caminho.display();
        travar(&self.tela).erro = Some(format!("Não foi possível abrir {nome}: {e}"));
    }
}

/// Porcentagem inteira; só chega a 100 quando termina.
pub fn porcento(fracao: f32) -> u32 {
    (fracao * 100.0) as u32
}

/// `1234567` vira `1.234.567`.
pub fn milhar(n: u64) -> String {
    let digitos = n.to_string();
    let mut saida = String::with_capacity(digitos.len() + digitos.len() / 3);
    for (i, c) in digitos.chars().enumerate() {
        if i > 0 && (digitos.len() - i).is_multiple_of(3) {
            saida.push('.');
        }
        saida.push(c);
    }
    saida
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rustnotes_core::solto::{RedeSimulada, Tempos};
    use rustnotes_core::source::ByteSource;
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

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

    const TAMANHO: u64 = 1_000_000_000;

    pub(crate) fn abrir_teste(p: &Path) -> io::Result<Document> {
        match p.to_str().unwrap() {
            "lenta" => Document::from_source(Arc::new(Lenta(TAMANHO)), None),
            "curta" => {
                let t: String = (0..5000).map(|i| format!("linha {i}\n")).collect();
                Document::from_source(Arc::new(MemSource(t.into_bytes())), None)
            }
            "rede" => {
                let t: String = (0..5000).map(|i| format!("linha {i}\n")).collect();
                let fonte = Arc::new(MemSource(t.into_bytes()));
                Document::da_rede(fonte.clone(), fonte, None)
            }
            // Um arquivo local tratado como se estivesse na rede
            outro => match outro.strip_prefix("rede:") {
                Some(p) => Document::open_como(Path::new(p), true),
                None => Document::open(Path::new(outro)),
            },
        }
    }

    /// Aceita pacotes. Com `rede:`, trata o arquivo como se estivesse na rede.
    pub(crate) fn abrir_pacote_teste(p: &Path) -> io::Result<Conteudo> {
        match p.to_str().unwrap().strip_prefix("rede:") {
            Some(p) => pacote::abrir_como(Path::new(p), true),
            None => pacote::abrir(p),
        }
    }

    pub(super) fn nova() -> Leitura {
        Leitura::iniciar_com(abrir_teste, || {})
    }

    pub(super) fn esperar(l: &Leitura, cond: impl Fn(&Tela) -> bool) -> Tela {
        let t = Instant::now();
        loop {
            let tela = l.tela();
            if cond(&tela) {
                return tela;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "demorou demais");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn com_vista(l: &Leitura, cond: impl Fn(&Vista) -> bool) -> Arc<Vista> {
        let tela = esperar(l, |t| t.vista.as_ref().is_some_and(|v| cond(v)));
        tela.vista.unwrap()
    }

    /// Conta as leituras feitas fora do pedido da tela.
    struct Contada(MemSource, Arc<AtomicUsize>);
    impl ByteSource for Contada {
        fn len(&self) -> io::Result<u64> {
            self.0.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.read_at(offset, buf)
        }
    }

    /// O Windows guarda o tamanho por `GUARDA` depois de fechar; o programa espera um pouco mais.
    const GUARDA: Duration = Duration::from_millis(400);

    fn na_rede(s: &RedeSimulada) -> Leitura {
        na_rede_com(s, Duration::from_millis(300))
    }

    fn na_rede_com(s: &RedeSimulada, paciencia: Duration) -> Leitura {
        let s = s.clone();
        let tempos = Tempos {
            ocio: Duration::from_millis(200),
            esfriar: Duration::from_millis(600),
            paciencia,
            confianca: Duration::from_secs(60),
        };
        let abrir = move |_: &Path| {
            let s = s.clone();
            Document::da_rede_por(move || Ok(s.abrir()), tempos)
        };
        let l = Leitura::iniciar_com(abrir, || {});
        l.pedir(Pedido::Abrir("x".into()));
        com_vista(&l, |v| !v.linhas.is_empty());
        l
    }

    fn acaba_em(v: &Vista, texto: &str) -> bool {
        v.linhas.last().is_some_and(|l| l.text == texto)
    }

    #[test]
    fn arquivo_da_rede_e_solto_e_avisa_do_que_chegou() {
        let s = RedeSimulada::nova("linha 0\n", GUARDA, false);
        let l = na_rede(&s);
        let t = Instant::now();
        while s.abertos() > 0 {
            assert!(t.elapsed() < Duration::from_secs(5), "continua aberto");
            std::thread::sleep(Duration::from_millis(20));
        }
        s.acrescentar("linha 1\n");
        let v = com_vista(&l, |v| v.ha_novo);
        assert!(acaba_em(&v, "linha 0") && !v.mudou);
        l.pedir(Pedido::MostrarNovo);
        let v = com_vista(&l, |v| acaba_em(v, "linha 1"));
        assert!(!v.ha_novo && v.ao_vivo == AoVivo::Desligado);
    }

    #[test]
    fn f5_na_rede_traz_o_que_chegou_mesmo_logo_depois_de_abrir() {
        let s = RedeSimulada::nova("linha 0\n", GUARDA, false);
        let l = na_rede(&s);
        s.acrescentar("linha 1\n");
        l.pedir(Pedido::Recarregar);
        com_vista(&l, |v| v.confirmando);
        let v = com_vista(&l, |v| acaba_em(v, "linha 1"));
        assert!(!v.confirmando && !v.ha_novo && v.ao_vivo == AoVivo::Desligado);
    }

    #[test]
    fn ao_vivo_na_rede_ve_o_que_o_windows_escondia() {
        let s = RedeSimulada::nova("linha 0\n", GUARDA, false);
        let l = na_rede(&s);
        l.pedir(Pedido::AoVivo(true));
        for i in 1..3 {
            let texto = format!("linha {i}");
            s.acrescentar(&format!("{texto}\n"));
            com_vista(&l, |v| acaba_em(v, &texto));
        }
    }

    #[test]
    fn ao_vivo_nao_solta_se_o_servidor_avisa() {
        let s = RedeSimulada::nova("linha 0\n", GUARDA, true);
        // Mais que o intervalo entre as conferências, como fora dos testes.
        let l = na_rede_com(&s, Duration::from_secs(2));
        l.pedir(Pedido::AoVivo(true));
        for i in 1..6 {
            let texto = format!("linha {i}");
            s.acrescentar(&format!("{texto}\n"));
            com_vista(&l, |v| acaba_em(v, &texto));
        }
        let antes = s.aberturas();
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(s.aberturas(), antes);
        assert!(s.abertos() > 0);
    }

    #[test]
    fn arquivo_solto_que_foi_trocado_nao_mistura_textos() {
        let texto = "velha linha de teste\n".repeat(100_000);
        let s = RedeSimulada::nova(&texto, GUARDA, false);
        let l = na_rede(&s);
        let t = Instant::now();
        while s.abertos() > 0 {
            assert!(t.elapsed() < Duration::from_secs(5), "continua aberto");
            std::thread::sleep(Duration::from_millis(20));
        }
        s.trocar(&"outra linha de teste\n".repeat(100_000));
        l.pedir(Pedido::Navegar(Nav::Fraction(0.5)));
        let t = esperar(&l, |t| t.erro.is_some());
        assert!(t.erro.unwrap().contains("Recarregue"));
        let v = com_vista(&l, |v| v.mudou);
        assert!(v.linhas.iter().all(|l| l.text.starts_with("velha")));
        l.pedir(Pedido::Recarregar);
        com_vista(&l, |v| !v.mudou && v.linhas[0].text.starts_with("outra"));
    }

    #[test]
    fn arquivo_da_rede_parado_nao_e_lido() {
        let leituras = Arc::new(AtomicUsize::new(0));
        let conta = leituras.clone();
        let abrir = move |_: &Path| {
            let dados = "uma linha\n".repeat(100_000).into_bytes();
            let fonte = Arc::new(Contada(MemSource(dados), conta.clone()));
            Document::da_rede(fonte.clone(), fonte, None)
        };
        let l = Leitura::iniciar_com(abrir, || {});
        l.pedir(Pedido::Abrir("x".into()));
        let v = com_vista(&l, |v| !v.linhas.is_empty());
        assert!(v.rede && v.parada && v.total == (0, false));
        for ligado in [false, true] {
            l.pedir(Pedido::AoVivo(ligado));
            std::thread::sleep(Duration::from_millis(300));
            let antes = leituras.load(Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(1500));
            assert_eq!(leituras.load(Ordering::Relaxed), antes, "ao vivo: {ligado}");
        }
    }

    #[test]
    fn ao_vivo_na_rede_acompanha_sem_numerar() {
        let mut arq = tempfile::NamedTempFile::new().unwrap();
        writeln!(arq, "linha 0").unwrap();
        let l = nova();
        l.pedir(Pedido::Abrir(
            format!("rede:{}", arq.path().display()).into(),
        ));
        l.pedir(Pedido::AoVivo(true));
        com_vista(&l, |v| v.ao_vivo == AoVivo::Ligado);
        writeln!(arq, "linha 1").unwrap();
        let v = com_vista(&l, |v| v.linhas.last().is_some_and(|l| l.text == "linha 1"));
        assert!(v.parada && v.total == (0, false));
        l.pedir(Pedido::ContinuarIndexacao);
        com_vista(&l, |v| v.total == (2, true) && v.linhas[1].line == Some(1));
    }

    #[test]
    fn rajada_de_pedidos_nao_prende_quem_envia() {
        let l = nova();
        l.pedir(Pedido::Visiveis(40));
        l.pedir(Pedido::Abrir("lenta".into()));
        com_vista(&l, |v| v.linhas.len() == 40);
        let t = Instant::now();
        for i in 0..200 {
            l.pedir(Pedido::Navegar(Nav::Fraction(f64::from(i) / 400.0)));
        }
        assert!(t.elapsed() < Duration::from_millis(50));
        // 200 saltos a 10 ms ou mais cada levariam pelo menos 2 s se nada fosse descartado
        let alvo = 199.0 / 400.0 * TAMANHO as f64;
        com_vista(&l, |v| (v.topo as f64 - alvo).abs() < 10_000.0);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    }

    #[test]
    fn a_tela_anterior_continua_disponivel() {
        let l = nova();
        l.pedir(Pedido::Abrir("lenta".into()));
        com_vista(&l, |v| !v.linhas.is_empty());
        l.pedir(Pedido::Navegar(Nav::Fraction(0.5)));
        let mut consultas = 0;
        loop {
            let t = Instant::now();
            let v = l.tela().vista.expect("a tela sumiu");
            assert!(t.elapsed() < Duration::from_millis(5));
            assert!(!v.linhas.is_empty());
            if v.topo > 0 {
                break;
            }
            consultas += 1;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(consultas > 0);
    }

    #[test]
    fn ir_para_linha_explica_quando_nao_da() {
        let l = nova();
        l.pedir(Pedido::Visiveis(10));
        l.pedir(Pedido::Abrir("curta".into()));
        com_vista(&l, |v| v.total == (5000, true));
        l.pedir(Pedido::IrParaLinha(4322));
        let v = com_vista(&l, |v| v.topo > 0);
        assert_eq!(v.linhas[0].text, "linha 4321");
        l.pedir(Pedido::IrParaLinha(5001));
        let t = esperar(&l, |t| t.aviso.is_some());
        assert_eq!(t.aviso.unwrap(), "O arquivo tem 5.000 linhas.");

        l.pedir(Pedido::Abrir("lenta".into()));
        com_vista(&l, |v| v.tamanho == TAMANHO);
        l.pedir(Pedido::IrParaLinha(TAMANHO / 100));
        let t = esperar(&l, |t| t.aviso.is_some());
        let aviso = t.aviso.unwrap();
        assert!(
            aviso.starts_with("Essa linha ainda não foi indexada ("),
            "{aviso}"
        );
    }

    #[test]
    fn falha_ao_abrir_preserva_o_que_estava_aberto() {
        let l = nova();
        l.pedir(Pedido::Abrir("curta".into()));
        com_vista(&l, |_| true);
        l.pedir(Pedido::Abrir("Z:/nao/existe.log".into()));
        let t = esperar(&l, |t| t.erro.is_some());
        assert!(t.erro.unwrap().contains("existe.log"));
        assert_eq!(t.vista.unwrap().caminho, Path::new("curta"));
    }

    #[test]
    fn avisa_quando_o_arquivo_encolhe_e_recarrega() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.log");
        std::fs::write(&p, "linha\n".repeat(1000)).unwrap();
        let l = nova();
        l.pedir(Pedido::Abrir(p.clone()));
        assert!(!com_vista(&l, |v| v.total.1).mudou);
        std::fs::write(&p, "nova\n").unwrap();
        com_vista(&l, |v| v.mudou);
        l.pedir(Pedido::Recarregar);
        let v = com_vista(&l, |v| !v.mudou);
        assert_eq!(v.linhas.len(), 1);
        assert_eq!(v.linhas[0].text, "nova");
    }

    #[test]
    fn parar_a_indexacao_mantem_a_leitura() {
        let l = nova();
        l.pedir(Pedido::Abrir("lenta".into()));
        com_vista(&l, |v| v.progresso > 0.0);
        l.pedir(Pedido::PararIndexacao);
        com_vista(&l, |v| v.parada);
        l.pedir(Pedido::Navegar(Nav::End));
        let v = com_vista(&l, |v| v.topo > TAMANHO / 2);
        assert!(!v.total.1);
    }

    /// Um log em disco que os testes fazem crescer.
    struct Registro {
        pasta: tempfile::TempDir,
        caminho: PathBuf,
    }

    impl Registro {
        fn novo(linhas: std::ops::Range<u32>) -> Self {
            let pasta = tempfile::tempdir().unwrap();
            let caminho = pasta.path().join("a.log");
            let r = Self { pasta, caminho };
            r.gravar(linhas);
            r
        }

        fn gravar(&self, linhas: std::ops::Range<u32>) {
            let mut o = std::fs::OpenOptions::new();
            let mut f = o.append(true).create(true).open(&self.caminho).unwrap();
            let t: String = linhas.map(|i| format!("linha {i}\n")).collect();
            f.write_all(t.as_bytes()).unwrap();
        }

        /// Como fazem os programas que trocam o log: o antigo muda de nome.
        fn trocar(&self, texto: &str) {
            std::fs::rename(&self.caminho, self.pasta.path().join("a.log.1")).unwrap();
            std::fs::write(&self.caminho, texto).unwrap();
        }

        fn abrir(&self) -> Leitura {
            let l = nova();
            l.pedir(Pedido::Visiveis(10));
            l.pedir(Pedido::Abrir(self.caminho.clone()));
            com_vista(&l, |v| v.total.1 && v.linhas.len() == 10);
            l
        }

        fn ao_vivo(&self) -> Leitura {
            let l = self.abrir();
            l.pedir(Pedido::AoVivo(true));
            com_vista(&l, |v| v.ao_vivo == AoVivo::Ligado && no_fim(v));
            l
        }
    }

    fn no_fim(v: &Vista) -> bool {
        v.topo == v.topo_do_fim
    }

    fn ultima(v: &Vista) -> &str {
        v.linhas.last().map_or("", |l| &l.text)
    }

    pub(super) fn consulta(t: &str) -> Option<Consulta> {
        Some(Consulta {
            texto: t.into(),
            ..Default::default()
        })
    }

    fn filtro_pronto(v: &Vista) -> bool {
        v.filtro.as_ref().is_some_and(|f| f.terminou)
    }

    #[test]
    fn ao_vivo_desligado_nao_muda_a_tela() {
        let r = Registro::novo(0..100);
        let l = r.abrir();
        l.pedir(Pedido::Navegar(Nav::End));
        let antes = com_vista(&l, no_fim);
        r.gravar(100..200);
        std::thread::sleep(Duration::from_millis(1300)); // mais que uma conferência
        l.pedir(Pedido::Navegar(Nav::End));
        std::thread::sleep(Duration::from_millis(50));
        let v = l.tela().vista.unwrap();
        assert_eq!(v.ao_vivo, AoVivo::Desligado);
        assert_eq!((v.topo, v.tamanho), (antes.topo, antes.tamanho));
        assert!(!v.mudou && v.linhas_novas == Some(0));
    }

    #[test]
    fn ao_vivo_acompanha_o_fim() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        for i in 1..4 {
            r.gravar(i * 100..(i + 1) * 100);
            let texto = format!("linha {}", (i + 1) * 100 - 1);
            let v = com_vista(&l, |v| ultima(v) == texto);
            assert_eq!(v.ao_vivo, AoVivo::Ligado);
            assert_eq!(v.linhas_novas, Some(0));
        }
        // Rolar para baixo no fim não pausa
        l.pedir(Pedido::Navegar(Nav::Rows(3)));
        l.pedir(Pedido::Navegar(Nav::PageDown));
        r.gravar(400..500);
        com_vista(&l, |v| ultima(v) == "linha 499");
        // Desligar congela o conteúdo
        l.pedir(Pedido::AoVivo(false));
        let v = com_vista(&l, |v| v.ao_vivo == AoVivo::Desligado);
        r.gravar(500..600);
        std::thread::sleep(Duration::from_millis(1300));
        assert_eq!(l.tela().vista.unwrap().tamanho, v.tamanho);
    }

    #[test]
    fn sair_do_fim_pausa_por_qualquer_meio() {
        let saidas: [fn() -> Pedido; 6] = [
            || Pedido::Navegar(Nav::Rows(-1)),
            || Pedido::Navegar(Nav::PageUp),
            || Pedido::Navegar(Nav::Fraction(0.5)),
            || Pedido::Navegar(Nav::Start),
            || Pedido::IrParaLinha(5),
            || Pedido::Proxima,
        ];
        for (i, saida) in saidas.into_iter().enumerate() {
            let r = Registro::novo(0..100);
            let l = r.ao_vivo();
            l.pedir(Pedido::Buscar(consulta("linha 7")));
            l.pedir(saida());
            let v = com_vista(&l, |v| v.ao_vivo == AoVivo::Pausado);
            assert!(!no_fim(&v), "{i}");
            r.gravar(100..150);
            com_vista(&l, |v| v.linhas_novas == Some(50));
            r.gravar(150..170);
            let depois = com_vista(&l, |v| v.linhas_novas == Some(70));
            assert_eq!(depois.topo, v.topo, "a tela se moveu ({i})");
            assert_eq!(depois.ao_vivo, AoVivo::Pausado);
        }
    }

    #[test]
    fn subir_e_descer_na_mesma_rajada_pausa() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        l.pedir(Pedido::Navegar(Nav::Rows(-3)));
        l.pedir(Pedido::Navegar(Nav::Rows(3)));
        l.pedir(Pedido::Navegar(Nav::End));
        com_vista(&l, |v| v.ao_vivo == AoVivo::Pausado && no_fim(v));
    }

    #[test]
    fn voltar_ao_fim_nao_retoma() {
        let voltas: [&[Nav]; 4] = [
            &[Nav::Rows(1000)],
            &[Nav::PageDown, Nav::PageDown],
            &[Nav::Fraction(1.0)],
            &[Nav::End],
        ];
        for volta in voltas {
            let r = Registro::novo(0..100);
            let l = r.ao_vivo();
            l.pedir(Pedido::Navegar(Nav::PageUp));
            com_vista(&l, |v| v.ao_vivo == AoVivo::Pausado);
            r.gravar(100..105);
            com_vista(&l, |v| v.linhas_novas == Some(5));
            for nav in volta {
                l.pedir(Pedido::Navegar(*nav));
            }
            let v = com_vista(&l, |v| no_fim(v) && v.linhas_novas == Some(0));
            assert_eq!(v.ao_vivo, AoVivo::Pausado, "{volta:?}");
            assert_eq!(ultima(&v), "linha 104");
            // Mesmo no fim, a tela não se move e a contagem recomeça
            r.gravar(105..125);
            let depois = com_vista(&l, |v| v.linhas_novas == Some(20));
            assert_eq!(depois.topo, v.topo, "{volta:?}");
            assert_eq!(depois.ao_vivo, AoVivo::Pausado);
        }
    }

    #[test]
    fn o_botao_retoma_e_vai_ao_fim() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        l.pedir(Pedido::Navegar(Nav::Start));
        com_vista(&l, |v| v.ao_vivo == AoVivo::Pausado);
        r.gravar(100..200);
        com_vista(&l, |v| v.linhas_novas == Some(100));
        l.pedir(Pedido::AoVivo(true));
        let v = com_vista(&l, |v| v.ao_vivo == AoVivo::Ligado);
        assert!(no_fim(&v) && v.linhas_novas == Some(0));
        assert_eq!(ultima(&v), "linha 199");
        r.gravar(200..300);
        com_vista(&l, |v| ultima(v) == "linha 299");
    }

    #[test]
    fn mudar_o_tamanho_da_janela_nao_pausa() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        for n in [30, 5] {
            l.pedir(Pedido::Visiveis(n));
            let v = com_vista(&l, |v| v.linhas.len() == n && no_fim(v));
            assert_eq!(v.ao_vivo, AoVivo::Ligado);
        }
    }

    #[test]
    fn rotacao_abre_o_arquivo_novo() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        l.pedir(Pedido::Filtrar(consulta("9")));
        com_vista(&l, filtro_pronto);
        r.trocar("novo 9\nnovo 8\n");
        let v = com_vista(&l, |v| ultima(v) == "novo 9" && filtro_pronto(v));
        assert_eq!(v.linhas.len(), 1, "o filtro continua valendo");
        assert_eq!(v.ao_vivo, AoVivo::Ligado);
        assert!(!v.mudou);
        assert!(l.tela().aviso.unwrap().contains("trocado"));
        r.gravar(9..10);
        com_vista(&l, |v| ultima(v) == "linha 9");
        // Esvaziar o mesmo arquivo também conta como troca
        std::fs::write(&r.caminho, "x 9\n").unwrap();
        com_vista(&l, |v| ultima(v) == "x 9");
    }

    #[test]
    fn log_trocado_durante_a_pausa_so_avisa() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        l.pedir(Pedido::Navegar(Nav::Start));
        com_vista(&l, |v| v.ao_vivo == AoVivo::Pausado);
        r.trocar("novo\n");
        let v = com_vista(&l, |v| v.mudou);
        assert_eq!(v.linhas[0].text, "linha 0");
        assert_eq!(v.ao_vivo, AoVivo::Pausado);
        l.pedir(Pedido::AoVivo(true));
        let v = com_vista(&l, |v| !v.mudou);
        assert_eq!(v.linhas[0].text, "novo");
        assert_eq!(v.ao_vivo, AoVivo::Ligado);
    }

    #[test]
    fn sem_ao_vivo_so_avisa() {
        let r = Registro::novo(0..100);
        let l = r.abrir();
        r.trocar(&"novo e maior\n".repeat(1000));
        let v = com_vista(&l, |v| v.mudou);
        assert_eq!(v.linhas[0].text, "linha 0");
        l.pedir(Pedido::Recarregar);
        let v = com_vista(&l, |v| !v.mudou);
        assert_eq!(v.linhas[0].text, "novo e maior");
    }

    #[test]
    fn filtrar_mantem_a_posicao() {
        let l = nova();
        l.pedir(Pedido::Visiveis(10));
        l.pedir(Pedido::Abrir("curta".into()));
        com_vista(&l, |v| v.total.1);
        l.pedir(Pedido::IrParaLinha(2001));
        com_vista(&l, |v| v.linhas[0].text == "linha 2000");
        l.pedir(Pedido::Filtrar(consulta("77")));
        let v = com_vista(&l, |v| filtro_pronto(v) && v.topo > 0);
        assert_eq!(v.linhas[0].text, "linha 2077");
        assert_eq!(v.linhas[0].line, Some(2077), "número original");
        assert!(v.linhas.iter().all(|l| l.text.contains("77")));
        l.pedir(Pedido::Navegar(Nav::Rows(1)));
        com_vista(&l, |v| v.linhas[0].text == "linha 2177");
        l.pedir(Pedido::Filtrar(None));
        let v = com_vista(&l, |v| v.filtro.is_none());
        assert_eq!(v.linhas[0].text, "linha 2177");
        assert_eq!(v.linhas[1].text, "linha 2178");
        // Com filtro, início, fim e barra valem para as linhas filtradas
        l.pedir(Pedido::Filtrar(consulta("77")));
        // Antes de o filtro terminar, o fim é o último resultado até ali
        com_vista(&l, filtro_pronto);
        l.pedir(Pedido::Navegar(Nav::End));
        com_vista(&l, |v| ultima(v) == "linha 4977" && no_fim(v));
        l.pedir(Pedido::Navegar(Nav::Fraction(0.0)));
        com_vista(&l, |v| v.linhas[0].text == "linha 77");
    }

    #[test]
    fn filtro_mostra_resultados_antes_de_terminar() {
        let l = nova();
        l.pedir(Pedido::Visiveis(10));
        l.pedir(Pedido::Abrir("lenta".into()));
        l.pedir(Pedido::Filtrar(consulta("x")));
        let v = com_vista(&l, |v| v.filtro.is_some() && v.linhas.len() == 10);
        assert!(!filtro_pronto(&v));
        let f = com_vista(&l, |v| v.filtro.as_ref().is_some_and(|f| f.progresso > 0.0));
        assert!(f.filtro.as_ref().unwrap().total > 0);
    }

    #[test]
    fn digitar_rapido_nao_acumula_varreduras() {
        let l = nova();
        l.pedir(Pedido::Visiveis(10));
        l.pedir(Pedido::Abrir("lenta".into()));
        com_vista(&l, |v| v.linhas.len() == 10);
        let t = Instant::now();
        for i in 0..30 {
            l.pedir(Pedido::Filtrar(consulta(&format!("termo {i}"))));
            l.pedir(Pedido::Buscar(consulta(&format!("termo {i}"))));
        }
        l.pedir(Pedido::Filtrar(consulta("xx")));
        assert!(t.elapsed() < Duration::from_millis(50));
        let v = com_vista(&l, |v| v.filtro.as_ref().is_some_and(|f| f.total > 0));
        assert_eq!(v.linhas.len(), 10);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    #[test]
    fn busca_avanca_volta_e_da_a_volta() {
        let l = nova();
        l.pedir(Pedido::Visiveis(12));
        l.pedir(Pedido::Abrir("curta".into()));
        l.pedir(Pedido::Buscar(consulta("LINHA 49")));
        let na_linha = |n: u64| {
            com_vista(&l, |v| {
                let mut linhas = v.linhas.iter();
                v.atual.is_some() && linhas.any(|l| Some(l.offset) == v.atual && l.line == Some(n))
            })
        };
        l.pedir(Pedido::Proxima);
        let v = na_linha(49);
        // O resultado aparece com linhas antes dele, e só o trecho encontrado é destacado
        assert_eq!(v.linhas[4].text, "linha 49");
        assert_eq!(v.destaques[4].len(), 1);
        assert_eq!(v.destaques[4][0], 0..8);
        assert!(v.destaques[3].is_empty());
        l.pedir(Pedido::Proxima);
        na_linha(490);
        l.pedir(Pedido::Proxima);
        let depois = na_linha(491);
        l.pedir(Pedido::Anterior);
        let v = na_linha(490);
        assert_eq!(v.topo, depois.topo, "o que já está visível não rola");
        l.pedir(Pedido::Anterior);
        na_linha(49);
        assert_eq!(l.tela().aviso, None);
        l.pedir(Pedido::Anterior);
        na_linha(4999);
        assert!(l.tela().aviso.unwrap().contains("continuou do fim"));
        l.pedir(Pedido::Proxima);
        na_linha(49);
        assert!(l.tela().aviso.unwrap().contains("continuou do início"));
        // Rolar muda o ponto de partida para o que está na tela
        l.pedir(Pedido::Navegar(Nav::Start));
        l.pedir(Pedido::IrParaLinha(4001));
        l.pedir(Pedido::Proxima);
        na_linha(4900);
        l.pedir(Pedido::Buscar(consulta("ausente")));
        l.pedir(Pedido::Proxima);
        esperar(&l, |t| {
            t.vista.as_ref().is_some_and(|v| v.atual.is_none())
                && t.aviso.as_ref().is_some_and(|a| a.contains("Nenhuma"))
        });
    }

    #[test]
    fn busca_dentro_do_filtro() {
        let l = nova();
        l.pedir(Pedido::Visiveis(10));
        l.pedir(Pedido::Abrir("curta".into()));
        l.pedir(Pedido::Filtrar(consulta("7")));
        l.pedir(Pedido::Buscar(consulta("49")));
        l.pedir(Pedido::Proxima);
        // A busca pode achar a linha antes de o filtro chegar até ela
        let achada = |v: &Vista| {
            let mut linhas = v.linhas.iter();
            linhas.any(|l| Some(l.offset) == v.atual && l.text == "linha 497")
        };
        let v = com_vista(&l, achada);
        assert!(v.linhas.iter().all(|l| l.text.contains('7')));
    }

    #[test]
    fn regex_invalida_mantem_o_resultado_anterior() {
        let l = nova();
        l.pedir(Pedido::Abrir("curta".into()));
        l.pedir(Pedido::Filtrar(consulta("77")));
        com_vista(&l, filtro_pronto);
        let ruim = Some(Consulta {
            texto: "(".into(),
            regex: true,
            diferenciar_maiusculas: false,
        });
        l.pedir(Pedido::Filtrar(ruim.clone()));
        l.pedir(Pedido::Buscar(ruim));
        let v = com_vista(&l, |v| {
            v.erro_do_filtro.is_some() && v.erro_da_busca.is_some()
        });
        assert!(
            v.erro_do_filtro
                .as_ref()
                .unwrap()
                .contains("Regex inválida")
        );
        assert_eq!(v.linhas[0].text, "linha 77");
        l.pedir(Pedido::Filtrar(consulta("77")));
        com_vista(&l, |v| v.erro_do_filtro.is_none() && filtro_pronto(v));
    }

    #[test]
    fn trocar_a_codificacao_refaz_o_filtro() {
        let mut arq = tempfile::NamedTempFile::new().unwrap();
        arq.write_all(b"a\xE7\xE3o\noutra\n").unwrap();
        let l = nova();
        l.pedir(Pedido::Abrir(arq.path().into()));
        l.pedir(Pedido::Filtrar(consulta("ção")));
        com_vista(&l, |v| filtro_pronto(v) && v.linhas.len() == 1);
        l.pedir(Pedido::Codificacao(TextEncoding::Utf8));
        com_vista(&l, |v| filtro_pronto(v) && v.linhas.is_empty());
        l.pedir(Pedido::Codificacao(TextEncoding::Windows1252));
        com_vista(&l, |v| filtro_pronto(v) && v.linhas.len() == 1);
    }

    #[test]
    fn ao_vivo_com_filtro() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        l.pedir(Pedido::Filtrar(consulta("7")));
        com_vista(&l, |v| filtro_pronto(v) && ultima(v) == "linha 97");
        r.gravar(100..200);
        let v = com_vista(&l, |v| ultima(v) == "linha 197");
        assert!(v.linhas.iter().all(|l| l.text.contains('7')));
        assert_eq!(v.ao_vivo, AoVivo::Ligado);
        // Pausado, só as linhas que passam no filtro contam como novas
        l.pedir(Pedido::Navegar(Nav::Rows(-1)));
        let v = com_vista(&l, |v| v.ao_vivo == AoVivo::Pausado);
        r.gravar(200..230);
        let depois = com_vista(&l, |v| v.linhas_novas == Some(3));
        assert_eq!(depois.topo, v.topo);
        l.pedir(Pedido::Navegar(Nav::End));
        let v = com_vista(&l, |v| v.linhas_novas == Some(0) && no_fim(v));
        assert_eq!(v.ao_vivo, AoVivo::Pausado);
        assert_eq!(ultima(&v), "linha 227");
    }

    #[test]
    fn abrir_outro_arquivo_comeca_do_zero() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        l.pedir(Pedido::Filtrar(consulta("7")));
        let antes = com_vista(&l, filtro_pronto).geracao;
        l.pedir(Pedido::Abrir("curta".into()));
        let v = com_vista(&l, |v| v.caminho == Path::new("curta"));
        assert!(v.filtro.is_none() && v.ao_vivo == AoVivo::Desligado);
        assert_ne!(v.geracao, antes);
    }

    #[test]
    fn continuar_a_indexacao() {
        let l = nova();
        l.pedir(Pedido::Abrir("lenta".into()));
        com_vista(&l, |v| v.progresso > 0.0);
        l.pedir(Pedido::PararIndexacao);
        let v = com_vista(&l, |v| v.parada);
        l.pedir(Pedido::ContinuarIndexacao);
        com_vista(&l, |d| !d.parada && d.progresso > v.progresso + 0.002);
    }

    /// Sem isso, a barra de status piscaria a cada linha nova.
    #[test]
    fn linhas_novas_ja_aparecem_contadas() {
        let r = Registro::novo(0..100);
        let l = r.ao_vivo();
        l.pedir(Pedido::Filtrar(consulta("7")));
        com_vista(&l, filtro_pronto);
        for i in 100..106 {
            let antes = l.tela().vista.unwrap().tamanho;
            r.gravar(i..i + 1);
            let v = com_vista(&l, |v| v.tamanho > antes);
            assert!(v.total.1 && filtro_pronto(&v), "{i}");
            assert_eq!(v.total.0, u64::from(i) + 1);
        }
    }

    /// O filtro pode terminar em qualquer ponto do laço; a tela final tem que aparecer.
    #[test]
    fn a_tela_final_do_filtro_sempre_aparece() {
        let falhas: Vec<_> = std::thread::scope(|s| {
            let testar = |i: u64| {
                let l = nova();
                l.pedir(Pedido::Visiveis(10));
                l.pedir(Pedido::Abrir("curta".into()));
                com_vista(&l, |v| v.total.1);
                l.pedir(Pedido::IrParaLinha(2001));
                com_vista(&l, |v| v.topo > 0);
                for _ in 0..12 {
                    l.pedir(Pedido::Filtrar(consulta("77")));
                    com_vista(&l, |v| filtro_pronto(v) && v.linhas[0].text == "linha 2077");
                    l.pedir(Pedido::Filtrar(None));
                    com_vista(&l, |v| v.filtro.is_none());
                    std::thread::sleep(Duration::from_micros(i * 100));
                }
            };
            let threads: Vec<_> = (0..16).map(|i| s.spawn(move || testar(i))).collect();
            threads.into_iter().filter_map(|t| t.join().err()).collect()
        });
        assert!(falhas.is_empty(), "{} de 16", falhas.len());
    }

    /// Entrega o pacote devagar, para dar tempo de pedir coisas durante a leitura.
    fn gz_grande(pasta: &Path) -> PathBuf {
        let texto: String = (0..3_000_000)
            .map(|i: u64| format!("linha {i} {}\n", i * 104_729 % 99_991))
            .collect();
        let p = pasta.join("a.gz");
        let arq = std::fs::File::create(&p).unwrap();
        let mut g = flate2::write::GzEncoder::new(arq, flate2::Compression::fast());
        g.write_all(texto.as_bytes()).unwrap();
        g.finish().unwrap();
        p
    }

    fn indo(v: &Vista) -> bool {
        v.pacote.as_ref().is_some_and(|p| p.indo_ao_fim)
    }

    #[test]
    fn ir_ao_fim_do_pacote_espera_e_pode_ser_cancelado() {
        let pasta = tempfile::tempdir().unwrap();
        let p = gz_grande(pasta.path());
        let l = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
        l.pedir(Pedido::Abrir(p));
        com_vista(&l, |v| !v.linhas.is_empty());
        l.pedir(Pedido::PararIndexacao);
        com_vista(&l, |v| v.parada);
        l.pedir(Pedido::Navegar(Nav::End));
        com_vista(&l, indo);
        assert_eq!(l.tela().oferta, Some(Oferta::LerAteOFim));
        l.pedir(Pedido::CancelarIda);
        com_vista(&l, |v| !indo(v));
        l.pedir(Pedido::Navegar(Nav::End));
        com_vista(&l, indo);
        l.pedir(Pedido::ContinuarIndexacao);
        let v = com_vista(&l, |v| v.total == (3_000_000, true) && v.topo > 0);
        assert!(v.linhas.last().unwrap().text.starts_with("linha 2999999 "));
        assert!(!indo(&v) && l.tela().aviso.is_none());
    }

    #[test]
    fn oculta_so_conta_o_que_chega() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "um\ndois").unwrap();
        let l = nova();
        l.pedir(Pedido::Abrir(f.path().into()));
        l.pedir(Pedido::AoVivo(true));
        com_vista(&l, |v| v.ao_vivo == AoVivo::Ligado && v.total.1);
        l.pedir(Pedido::Ocultar(true));
        // O pedido foi atendido quando o seguinte também foi.
        std::thread::sleep(Duration::from_millis(50));
        let antes = l.tela().vista.unwrap();
        writeln!(f, "três\nquatro\ncinco").unwrap();
        let t = esperar(&l, |t| t.resumo.linhas_novas == Some(3));
        assert!(Arc::ptr_eq(&antes, &t.vista.unwrap()), "montou a tela");
        l.pedir(Pedido::Ocultar(false));
        let v = com_vista(&l, |v| v.linhas.len() == 5);
        assert_eq!((v.linhas_novas, v.ao_vivo), (Some(0), AoVivo::Ligado));
        assert_eq!(l.tela().resumo.linhas_novas, Some(0));
    }

    #[test]
    fn oculta_filtra_e_mostra_ao_voltar() {
        let l = nova();
        l.pedir(Pedido::Ocultar(true));
        l.pedir(Pedido::Abrir("curta".into()));
        l.pedir(Pedido::Filtrar(consulta("99")));
        esperar(&l, |t| {
            !t.abrindo
                && t.resumo
                    == Resumo {
                        linhas_novas: Some(0),
                        ..Default::default()
                    }
        });
        assert!(!l.tela().vazia());
        l.pedir(Pedido::Ocultar(false));
        let v = com_vista(&l, |v| v.filtro.as_ref().is_some_and(|f| f.terminou));
        assert!(!v.linhas.is_empty() && v.linhas.iter().all(|l| l.text.contains("99")));
    }

    #[test]
    fn falha_ao_abrir_fica_na_tela_e_da_para_tentar_de_novo() {
        let pasta = tempfile::tempdir().unwrap();
        let p = pasta.path().join("a.log");
        // Sem segurar a abertura, ela às vezes falha antes de alguém ver que começou.
        let (soltar, solta) = channel();
        let abrir = move |p: &Path| {
            let _ = solta.recv();
            abrir_teste(p)
        };
        let l = Leitura::iniciar_com(abrir, || {});
        assert!(l.tela().vazia());
        l.pedir(Pedido::Abrir(p.clone()));
        assert!(!l.tela().vazia());
        // Depois disto, nenhuma abertura espera mais.
        soltar.send(()).unwrap();
        drop(soltar);
        let t = esperar(&l, |t| !t.abrindo);
        assert!(t.nao_abriu().unwrap().contains("a.log"));
        std::fs::write(&p, "agora sim").unwrap();
        l.pedir(Pedido::Abrir(p));
        com_vista(&l, |v| v.linhas[0].text == "agora sim");
        assert!(l.tela().erro.is_none());
    }

    #[test]
    fn abrir_e_fechar_reaproveita_as_threads() {
        let threads = Arc::new(Mutex::new(std::collections::HashSet::new()));
        for _ in 0..200 {
            let (usadas, vivo) = (threads.clone(), Arc::new(()));
            let dele = vivo.clone();
            let abrir = move |p: &Path| {
                let _ = &dele;
                travar(&usadas).insert(std::thread::current().id());
                abrir_teste(p)
            };
            let l = Leitura::iniciar_com(abrir, || {});
            l.pedir(Pedido::Abrir("curta".into()));
            com_vista(&l, |v| !v.linhas.is_empty());
            drop(l);
            let t = Instant::now();
            while Arc::strong_count(&vivo) > 1 {
                assert!(
                    t.elapsed() < Duration::from_secs(10),
                    "a leitura não acabou"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        // Os outros testes disputam as mesmas threads.
        let n = travar(&threads).len();
        assert!(n < 100, "{n}");
    }

    #[test]
    fn recarregar_volta_a_mesma_entrada_do_pacote() {
        let pasta = tempfile::tempdir().unwrap();
        let p = pasta.path().join("a.zip");
        let gravar = |nomes: [&str; 2], texto: &str| {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            for nome in nomes {
                let o = zip::write::SimpleFileOptions::default();
                z.start_file(nome, o).unwrap();
                write!(z, "{texto} {nome}").unwrap();
            }
            z.finish().unwrap();
        };
        gravar(["a", "b"], "antes");
        let l = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
        l.pedir(Pedido::Abrir(p.clone()));
        esperar(&l, |t| t.lista.is_some());
        l.pedir(Pedido::EscolherEntrada(1));
        com_vista(&l, |v| v.linhas[0].text == "antes b");
        gravar(["a", "b"], "depois de tudo");
        com_vista(&l, |v| v.mudou);
        l.pedir(Pedido::Recarregar);
        let v = com_vista(&l, |v| !v.mudou && v.linhas[0].text == "depois de tudo b");
        assert_eq!(v.pacote.as_ref().unwrap().entrada.as_deref(), Some("b"));
        gravar(["a", "outro"], "mais uma vez, outro texto");
        com_vista(&l, |v| v.mudou);
        l.pedir(Pedido::Recarregar);
        let t = esperar(&l, |t| t.erro.is_some());
        assert!(t.erro.unwrap().contains("abra-o de novo"));
    }

    #[test]
    fn recarregar_espera_a_mesma_entrada_do_tar_gz() {
        let pasta = tempfile::tempdir().unwrap();
        let p = pasta.path().join("a.tar.gz");
        let gravar = |texto: &str| {
            let g = flate2::write::GzEncoder::new(
                std::fs::File::create(&p).unwrap(),
                flate2::Compression::fast(),
            );
            let mut t = tar::Builder::new(g);
            let grande = "x\n".repeat(200_000_000);
            for (nome, texto) in [("grande", &*grande), ("b", texto)] {
                let mut h = tar::Header::new_gnu();
                h.set_size(texto.len() as u64);
                t.append_data(&mut h, nome, texto.as_bytes()).unwrap();
            }
            t.into_inner().unwrap().finish().unwrap();
        };
        gravar("antes");
        let l = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
        l.pedir(Pedido::Abrir(p.clone()));
        esperar(&l, |t| t.andamento_da_lista.completa);
        l.pedir(Pedido::EscolherEntrada(1));
        com_vista(&l, |v| v.linhas[0].text == "antes");
        gravar("depois de tudo");
        com_vista(&l, |v| v.mudou);
        l.pedir(Pedido::Recarregar);
        com_vista(&l, |v| !v.mudou && v.linhas[0].text == "depois de tudo");
    }

    /// Um passo de cada vez, sem a thread: o teste não depende da velocidade da máquina.
    #[test]
    fn na_rede_o_texto_seguinte_chega_logo_ao_rolar() {
        let pasta = tempfile::tempdir().unwrap();
        let p = gz_grande(pasta.path());
        let mut t = Trabalho::novo(abrir_pacote_teste, || {});
        let abrir = Pedido::Abrir(format!("rede:{}", p.display()).into());
        t.atender(vec![abrir]).unwrap();
        for _ in 0..3 {
            t.atender(vec![Pedido::Navegar(Nav::Fraction(1.0))])
                .unwrap();
            let a = t.aberto.as_ref().unwrap();
            assert!(!a.doc.pausada(), "a prioridade da tela seguraria o texto");
            assert!(a.trabalhando(), "não pediu mais texto");

            // Tudo o que foi pedido chega antes de a tela olhar.
            let inicio = Instant::now();
            while a.doc.passagem().unwrap().lendo {
                assert!(inicio.elapsed() < Duration::from_secs(60), "não chegou");
                std::thread::sleep(Duration::from_millis(1));
            }
            let antes = a.doc.len();
            assert!(a.trabalhando(), "só olharia de novo na próxima conferência");
            t.trabalhava = true;
            assert!(t.espera() <= INTERVALO_TRABALHANDO);

            t.acompanhar().unwrap();
            let a = t.aberto.as_ref().unwrap();
            assert!(a.doc.len() > antes);
            assert!(!a.trabalhando(), "nada mais foi pedido");
        }
    }
}
