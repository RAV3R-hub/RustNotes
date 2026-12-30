//! Barra à esquerda com os logs favoritos, aberta com `Ctrl+B`.

mod agrupar;
mod arrastar;
mod varios;
mod virada;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use eframe::egui::containers::menu::MenuButton;
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Id, Key, Layout, Modifiers, Panel, PointerButton,
    Pos2, Rect, RichText, Sense, TextEdit, Ui, vec2,
};
use rustnotes_core::favoritos::conferente::{Alvo, Conferente, Falha, Resposta, Situacao};
use rustnotes_core::favoritos::explorador::Explorador;
use rustnotes_core::favoritos::lista::{Categoria, Favorito, Lista, Mudanca};
use rustnotes_core::favoritos::modelo::{DATA, Dia, Formato, Modelo};
use rustnotes_core::fio;
use rustnotes_core::preferencias::{Preferencias, Tema};

use self::agrupar::Agrupar;
use self::arrastar::{Alca, Desenho, Linha, Quem};
use self::varios::Varios;
pub(super) use self::virada::Aberta;
use self::virada::Virada;
use super::tema;
use crate::disco::Disco;

const LARGURA: f32 = 260.0;
const LARGURA_MINIMA: f32 = 180.0;
const ALTURA_DA_LINHA: f32 = 26.0;
const RECUO: f32 = 16.0;
/// Mais para dentro, o recuo diminui, para sobrar lugar para o nome na barra estreita.
const NIVEIS_COM_RECUO: usize = 4;
const RECUO_MENOR: f32 = 6.0;
/// O + de cada categoria.
const LARGURA_DO_MAIS: f32 = 26.0;
/// Os três no alto da barra.
const BOTAO_DO_TOPO: f32 = 30.0;
const ALTURA_DA_PREVIA: f32 = 64.0;
/// Com as duas barras abertas, o texto precisa ficar com pelo menos isto.
const TEXTO_MINIMO: f32 = 400.0;
/// Escolha do Claude: folgado, e o último ainda cabe na barra mais estreita. Uma lista com mais
/// níveis aparece inteira.
const NIVEIS: usize = 10;
/// Acima disto, abrir todos pergunta antes.
const MUITOS_LOGS: usize = 10;
const ALTURA_DOS_LUGARES: f32 = 400.0;
const DIAS_NO_MENU: usize = 10;
const SEM_CATEGORIA: &str = "Sem categoria";
const NIVEL_PRINCIPAL: &str = "Nível principal";

/// Um favorito com o alvo já pronto, para não refazer a cada quadro.
struct Item {
    favorito: Favorito,
    alvo: Result<Alvo, &'static str>,
}

/// O log de hoje não abriu, e alguém precisa saber por quê.
struct SemLog {
    id: String,
}

enum Confirmar {
    Favorito(String),
    Categoria(String),
    /// Abrir os logs de hoje dela, que são muitos.
    AbrirTodos(String),
}

/// O nome de uma categoria nova ou de uma que já existe.
struct NomeDaCategoria {
    id: Option<String>,
    dentro_de: Option<String>,
    nome: String,
    focar: bool,
}

struct Formulario {
    /// O favorito que está sendo editado.
    id: Option<String>,
    nome: String,
    categoria: Option<String>,
    pasta: String,
    modelo: String,
    formato: Formato,
    /// O que estava escrito quando a verificação pôde começar: letra por letra, cada pedaço do
    /// nome de um servidor seria uma consulta.
    conferido: Option<(String, String)>,
    /// O dia e o mês podem estar trocados.
    ambiguo: bool,
    focar: bool,
}

/// Onde o mouse está, em pontos da janela. O Windows não conta isso ao arrastar um arquivo.
pub(super) type OndeSoltou = dyn Fn(&egui::Context) -> Option<Pos2>;

pub(super) struct Painel {
    aberto: bool,
    /// Foi a última barra aberta: se não couberem as duas, é ela que fica.
    recente: bool,
    /// Apareceu no último quadro.
    visivel: bool,
    /// As pastas ainda não foram conferidas para ela.
    surgiu: bool,
    area: Rect,
    disco: Disco,
    versao: u64,
    preferencias: Preferencias,
    lista: Lista,
    itens: Vec<Item>,
    so_leitura: bool,
    aviso: Option<String>,
    pub(super) conferente: Conferente,
    /// O dia de hoje, que os testes escolhem.
    pub(super) hoje: Box<dyn Fn() -> Dia>,
    pub(super) onde_soltou: Box<OndeSoltou>,
    /// Alguém clicou, e a resposta ainda não chegou.
    esperando: Option<String>,
    sem_log: Option<SemLog>,
    confirmar: Option<Confirmar>,
    categoria: Option<NomeDaCategoria>,
    agrupar: Option<Agrupar>,
    formulario: Option<Formulario>,
    /// Arquivos soltos na barra, à espera do formulário.
    fila: Vec<PathBuf>,
    /// O que saiu do diálogo do Windows, para o formulário aberto.
    escolhido: Arc<Mutex<Option<PathBuf>>>,
    escolhendo: Arc<AtomicBool>,
    pasta_escolhida: Arc<Mutex<Option<PathBuf>>>,
    pub(super) explorador: Explorador,
    varios: Option<Varios>,
    /// Os favoritos de uma categoria, à espera das respostas para abrir juntos.
    abrindo: Option<Vec<String>>,
    /// Os que não abriram, e por quê.
    faltaram: Vec<(String, String)>,
    arrastando: Option<Alca>,
    /// O dia do último quadro, para perceber a meia-noite.
    dia_visto: Option<Dia>,
    viradas: Vec<Virada>,
    /// O que a janela deve abrir.
    pub(super) abrir: Vec<PathBuf>,
}

/// Compara só o texto: perguntar ao disco poderia travar a janela.
pub(super) fn normal(p: &Path) -> String {
    let p = std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
    p.to_string_lossy().to_lowercase()
}

fn soltou_no_windows(ctx: &egui::Context) -> Option<Pos2> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: `p` é escrito inteiro pelo Windows.
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return None;
    }
    let janela = ctx.input(|i| i.viewport().inner_rect)?;
    let escala = ctx.pixels_per_point();
    let mouse = egui::pos2(p.x as f32, p.y as f32) / escala;
    Some((mouse - janela.min).to_pos2())
}

/// Como `loja01 - app.agent`. Uma pasta `logs` diz pouco: vale a de fora.
fn nome_sugerido(pasta: &Path, modelo: &Modelo) -> String {
    let comum = |p: &str| ["log", "logs"].contains(&p.to_lowercase().as_str());
    let mut pastas = pasta.iter().rev().map(|p| p.to_string_lossy());
    let dela = pastas.find(|p| !comum(p)).unwrap_or_default();
    let dela = dela.trim_matches(['\\', '/']).to_owned();
    let texto = modelo.texto();
    let log = texto.split(DATA).next().unwrap_or_default();
    let log = if modelo.formato().is_some() && !log.is_empty() {
        log.trim_end_matches(['.', '-', '_', ' '])
    } else {
        texto
    };
    if dela.is_empty() {
        log.into()
    } else {
        format!("{dela} - {log}")
    }
}

fn falhou(f: Falha, pasta: &Path) -> String {
    match f {
        Falha::PastaNaoExiste => format!("A pasta não existe: {}", pasta.display()),
        Falha::SemAcesso => "O Windows recusou o acesso a esta pasta.".into(),
        Falha::SemResposta => "O servidor não respondeu. Não dá para saber se o log existe.".into(),
        Falha::SemUnidade => {
            let letra: PathBuf = pasta.components().take(1).collect();
            format!("A unidade {} não está conectada.", letra.display())
        }
    }
}

/// Tem data e hora de alguma coisa que falta mesmo, e não só de uma resposta que não veio.
fn falta(s: Situacao) -> bool {
    matches!(
        s,
        Situacao::NaoEncontrado | Situacao::Falhou(Falha::PastaNaoExiste)
    )
}

fn sinal(s: Situacao, c: &tema::Cores) -> Option<(&'static str, Color32)> {
    match s {
        Situacao::Encontrado => None,
        Situacao::Verificando => Some(("…", c.fraca)),
        s if falta(s) => Some(("⚠", c.erro)),
        _ => Some(("⊘", c.fraca)),
    }
}

/// O que alguém pediu em uma linha da barra.
enum Clique {
    Abrir(String),
    Verificar(String),
    Editar(String),
    Remover(String),
    Mover(String, Option<String>),
    Recolher(String, bool),
    Adicionar(Option<String>),
    AdicionarVarios(Option<String>),
    AbrirTodos(String),
    /// Um dia que foi escolhido pela data.
    AbrirOutroDia(PathBuf),
    NovaCategoria(Option<String>),
    MoverCategoria(String, Option<String>),
    Agrupar(String),
    Renomear(String),
    Excluir(String),
}

impl Painel {
    pub(super) fn novo(pasta: Option<PathBuf>, ctx: &egui::Context) -> Self {
        let avisar = ctx.clone();
        let disco = Disco::novo(pasta, move || avisar.request_repaint());
        let avisar = ctx.clone();
        let de_varios = ctx.clone();
        let mut painel = Self {
            aberto: false,
            recente: false,
            visivel: false,
            surgiu: false,
            area: Rect::NOTHING,
            disco,
            versao: 0,
            preferencias: Preferencias::default(),
            lista: Lista::default(),
            itens: Vec::new(),
            so_leitura: false,
            aviso: None,
            conferente: Conferente::novo(move || avisar.request_repaint()),
            hoje: Box::new(Dia::hoje),
            onde_soltou: Box::new(soltou_no_windows),
            esperando: None,
            sem_log: None,
            confirmar: None,
            categoria: None,
            agrupar: None,
            formulario: None,
            fila: Vec::new(),
            escolhido: Arc::default(),
            escolhendo: Arc::default(),
            pasta_escolhida: Arc::default(),
            explorador: Explorador::novo(move || de_varios.request_repaint()),
            varios: None,
            abrindo: None,
            faltaram: Vec::new(),
            arrastando: None,
            dia_visto: None,
            viradas: Vec::new(),
            abrir: Vec::new(),
        };
        if let Some(p) = painel.disco.preferencias() {
            painel.usar(ctx, p);
        }
        painel
    }

    fn usar(&mut self, ctx: &egui::Context, p: Preferencias) {
        self.preferencias = p;
        self.aberto = p.favoritos_abertos;
        tema::escolher(ctx, p.tema);
        self.disco.vigiar(self.aberto);
    }

    pub(super) fn escolher_tema(&mut self, ctx: &egui::Context, t: Tema) {
        self.preferencias.tema = t;
        tema::escolher(ctx, t);
        self.disco.preferir(self.preferencias);
    }

    pub(super) fn aparece(&self) -> bool {
        self.aberto && self.visivel
    }

    /// Se a barra está aberta mas escondida por falta de espaço, ela volta.
    pub(super) fn alternar(&mut self) {
        self.aberto = !self.aparece();
        self.recente = self.aberto;
        self.preferencias.favoritos_abertos = self.aberto;
        self.disco.preferir(self.preferencias);
        self.disco.vigiar(self.aberto);
    }

    pub(super) fn so_leitura(&self) -> bool {
        self.so_leitura
    }

    pub(super) fn pedir_favorito(&mut self, ctx: &egui::Context) {
        self.atender(ctx, Clique::Adicionar(None));
    }

    pub(super) fn pedir_varios(&mut self, ctx: &egui::Context) {
        self.atender(ctx, Clique::AdicionarVarios(None));
    }

    pub(super) fn pedir_categoria(&mut self, ctx: &egui::Context) {
        self.atender(ctx, Clique::NovaCategoria(None));
    }

    fn mudar(&mut self, m: Mudanca) {
        self.lista.aplicar(&m);
        self.refazer();
        self.disco.mudar(m);
    }

    fn refazer(&mut self) {
        let item = |f: &Favorito| Item {
            alvo: f.modelo().map(|modelo| Alvo {
                pasta: f.pasta.clone(),
                modelo,
            }),
            favorito: f.clone(),
        };
        self.itens = self.lista.favoritos.iter().map(item).collect();
    }

    #[cfg(test)]
    pub(super) fn area(&self) -> Rect {
        self.area
    }

    #[cfg(test)]
    pub(super) fn lista_atual(&self) -> &Lista {
        &self.lista
    }

    fn item(&self, id: &str) -> Option<&Item> {
        self.itens.iter().find(|i| i.favorito.id == id)
    }

    /// Todas as categorias que o contêm estão abertas?
    fn a_vista(&self, categoria: Option<&str>) -> bool {
        let mut fora = categoria;
        while let Some(c) = fora.and_then(|id| self.lista.categoria(id)) {
            if c.recolhida {
                return false;
            }
            fora = c.dentro_de.as_deref();
        }
        true
    }

    /// Antes de desenhar: o que chegou do disco e das pastas.
    pub(super) fn preparar(&mut self, ctx: &egui::Context) {
        if let Some(p) = self.disco.atrasadas() {
            self.usar(ctx, p);
        }
        if let Some(n) = self.disco.novidade(&mut self.versao) {
            self.lista = n.lida.lista;
            self.so_leitura = n.lida.so_leitura;
            self.aviso = n.erro.or(n.lida.aviso);
            self.refazer();
        }
        self.proximo_da_fila();
        let (hoje, agora) = ((self.hoje)(), Instant::now());
        let mut alvos = Vec::new();
        for i in &self.itens {
            let id = &i.favorito.id;
            let clicado = self.esperando.as_ref() == Some(id)
                || self.abrindo.as_ref().is_some_and(|a| a.contains(id))
                || self
                    .viradas
                    .iter()
                    .any(|v| v.procura() && v.favorito == *id);
            let visto = self.aparece() && self.a_vista(i.favorito.categoria.as_deref());
            if (visto || clicado)
                && let Ok(a) = &i.alvo
            {
                alvos.push(a.clone());
            }
        }
        alvos.extend(
            self.formulario
                .as_ref()
                .and_then(Formulario::alvo_conferido),
        );
        if !alvos.is_empty()
            && let Some(quando) = self.conferente.conferir(&alvos, hoje, agora)
        {
            ctx.request_repaint_after(quando.saturating_duration_since(agora));
        }
        self.atender_o_clique(hoje, agora);
        self.atender_a_categoria(hoje);
    }

    fn resposta(&self, item: &Item) -> Option<Resposta> {
        let alvo = item.alvo.as_ref().ok()?;
        let hoje = (self.hoje)();
        Some(self.conferente.resposta(alvo, hoje, Instant::now()))
    }

    /// Abre o log de hoje, e só ele.
    fn clicar(&mut self, id: &str) {
        self.sem_log = None;
        self.esperando = Some(id.into());
        if let Some(i) = self.item(id)
            && let Ok(a) = &i.alvo
            && self
                .resposta(i)
                .is_some_and(|r| r.situacao != Situacao::Encontrado)
        {
            self.conferente.ja(&a.pasta);
        }
    }

    fn atender_o_clique(&mut self, hoje: Dia, agora: Instant) {
        let Some(id) = self.esperando.clone() else {
            return;
        };
        let Some(i) = self.item(&id) else {
            self.esperando = None;
            return;
        };
        let caminho = match &i.alvo {
            Err(_) => None,
            Ok(a) => {
                let r = self.conferente.resposta(a, hoje, agora);
                match (r.situacao, r.nome) {
                    (Situacao::Encontrado, Some(nome)) => Some(a.pasta.join(nome)),
                    _ if r.conferindo => return,
                    _ => None,
                }
            }
        };
        self.esperando = None;
        match caminho {
            Some(c) => self.abrir.push(c),
            None => self.sem_log = Some(SemLog { id }),
        }
    }

    /// Um arquivo por vez passa pelo formulário.
    fn proximo_da_fila(&mut self) {
        if self.formulario.is_none() && !self.fila.is_empty() {
            let c = self.fila.remove(0);
            self.adicionar(&c, None);
        }
    }

    /// Mostra o formulário com o que dá para saber pelo caminho.
    pub(super) fn adicionar(&mut self, arquivo: &Path, categoria: Option<String>) {
        let arquivo = std::path::absolute(arquivo).unwrap_or_else(|_| arquivo.to_owned());
        let (Some(pasta), Some(nome)) = (arquivo.parent(), arquivo.file_name()) else {
            return;
        };
        let mut f = Formulario::vazio(categoria);
        f.usar_arquivo(pasta, &nome.to_string_lossy());
        self.formulario = Some(f);
    }

    /// Os arquivos soltos na barra viram favoritos, em vez de abrir. Devolve se eram para ela.
    pub(super) fn receber(&mut self, ctx: &egui::Context, arquivos: &[PathBuf]) -> bool {
        let dentro = self.aparece()
            && !arquivos.is_empty()
            && (self.onde_soltou)(ctx).is_some_and(|p| self.area.contains(p));
        if dentro {
            self.fila.extend_from_slice(arquivos);
        }
        dentro
    }

    /// O diálogo do Windows roda em outra thread, para a janela continuar respondendo.
    fn escolher_no_windows(&mut self, ctx: &egui::Context, pasta: bool) {
        if self.escolhendo.swap(true, Ordering::Relaxed) {
            return;
        }
        let saida = if pasta {
            self.pasta_escolhida.clone()
        } else {
            self.escolhido.clone()
        };
        let (ocupado, ctx) = (self.escolhendo.clone(), ctx.clone());
        fio::iniciar(move || {
            let dialogo = rfd::FileDialog::new();
            let escolhido = if pasta {
                dialogo
                    .set_title("Escolher uma pasta de logs")
                    .pick_folder()
            } else {
                dialogo
                    .set_title("Escolher um log para os favoritos")
                    .pick_file()
            };
            *saida.lock().unwrap_or_else(PoisonError::into_inner) = escolhido;
            ocupado.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    /// Decide quais barras cabem. Devolve se a da direita pode aparecer.
    pub(super) fn repartir(&mut self, largura: f32, lateral: bool, abriu_a_lateral: bool) -> bool {
        if abriu_a_lateral {
            self.recente = false;
        }
        let minha = self.preferencias.largura_dos_favoritos.unwrap_or(LARGURA);
        let cabem = largura - minha - super::lateral::LARGURA >= TEXTO_MINIMO;
        let disputa = self.aberto && lateral && !cabem;
        let antes = std::mem::replace(&mut self.visivel, self.aberto && (!disputa || self.recente));
        self.surgiu = self.visivel && !antes;
        !disputa || !self.recente
    }

    pub(super) fn mostrar(&mut self, ui: &mut Ui, abertos: &[String]) {
        self.area = Rect::NOTHING;
        if !self.aparece() {
            return;
        }
        if self.surgiu {
            ui.ctx().request_repaint();
        }
        let metade = (ui.max_rect().width() / 2.0).max(LARGURA_MINIMA);
        let moldura = egui::Frame::new()
            .fill(tema::cores(ui).barra)
            .inner_margin(egui::Margin::symmetric(8, 10));
        let inicial = self.preferencias.largura_dos_favoritos.unwrap_or(LARGURA);
        let painel = Panel::left("favoritos")
            .default_size(inicial)
            .size_range(LARGURA_MINIMA..=metade)
            .resizable(true)
            .frame(moldura)
            .show(ui, |ui| self.conteudo(ui, abertos));
        self.area = painel.response.rect;
        let largura = self.area.width().round();
        let soltou = !ui.input(|i| i.pointer.any_down());
        if soltou && (largura - inicial).abs() >= 1.0 && largura < metade {
            self.preferencias.largura_dos_favoritos = Some(largura);
            self.disco.preferir(self.preferencias);
        }
    }

    fn conteudo(&mut self, ui: &mut Ui, abertos: &[String]) {
        let mut d = Desenho::default();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Favoritos").size(15.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let botao = |texto| {
                    let texto = RichText::new(texto).size(18.0);
                    Button::new(texto).min_size(egui::Vec2::splat(BOTAO_DO_TOPO))
                };
                ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                let fechar = ui.add(botao("×"));
                if fechar.on_hover_text("Fechar esta barra (Ctrl+B)").clicked() {
                    self.alternar();
                }
                let de_novo = ui.add(botao("⟳"));
                if de_novo.on_hover_text("Verificar agora").clicked() {
                    self.verificar_tudo();
                }
                if !self.so_leitura {
                    let menu = MenuButton::from_button(botao("+"));
                    let (mais, _) = menu.ui(ui, |ui| {
                        if ui.button("Adicionar favorito…").clicked() {
                            d.pedido = Some(Clique::Adicionar(None));
                        }
                        if ui.button("Adicionar vários de uma pasta…").clicked() {
                            d.pedido = Some(Clique::AdicionarVarios(None));
                        }
                        if ui.button("Nova categoria…").clicked() {
                            d.pedido = Some(Clique::NovaCategoria(None));
                        }
                    });
                    mais.on_hover_text("Adicionar");
                }
            });
        });
        ui.add_space(4.0);
        if let Some(a) = self.aviso.clone() {
            ui.colored_label(tema::cores(ui).erro, a);
            if ui.small_button("Entendi").clicked() {
                self.aviso = None;
            }
            ui.add_space(4.0);
        }
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            ui.colored_label(tema::cores(ui).ativo, "Solte aqui para adicionar.");
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if self.itens.is_empty() && self.lista.categorias.is_empty() {
                    ui.weak(
                        "Nenhum favorito ainda. Clique com o botão direito em uma aba, arraste \
                         um arquivo para cá ou use o +.",
                    );
                    return;
                }
                self.nivel(ui, None, 0, abertos, &mut d);
                self.arrastar(ui, &d);
            });
        if let Some(p) = d.pedido {
            self.atender(ui.ctx(), p);
        }
    }

    fn nivel(
        &self,
        ui: &mut Ui,
        dentro_de: Option<&str>,
        nivel: usize,
        abertos: &[String],
        d: &mut Desenho,
    ) {
        for c in self.lista.dentro_de(dentro_de) {
            self.linha_da_categoria(ui, c, nivel, d);
            if !c.recolhida {
                self.nivel(ui, Some(&c.id), nivel + 1, abertos, d);
            }
        }
        let mut meus = self
            .itens
            .iter()
            .filter(|i| i.favorito.categoria.as_deref() == dentro_de);
        if nivel == 0 && !self.lista.categorias.is_empty() {
            let mut meus = meus.peekable();
            if meus.peek().is_some() {
                let id = Id::unique("sem categoria");
                let r = linha(ui, id, 0, None, SEM_CATEGORIA, true, None);
                d.linhas.push(Linha {
                    onde: r.rect,
                    quem: Quem::SemCategoria,
                });
            }
            meus.for_each(|i| self.linha_do_favorito(ui, i, 1, abertos, d));
        } else {
            meus.by_ref()
                .for_each(|i| self.linha_do_favorito(ui, i, nivel, abertos, d));
        }
    }

    fn logs_em(&self, categoria: &str) -> usize {
        let ramo = self.lista.ramo(categoria);
        let categorias = self
            .itens
            .iter()
            .filter_map(|i| i.favorito.categoria.as_ref());
        categorias.filter(|c| ramo.contains(*c)).count()
    }

    /// Alguma coisa aqui dentro está sem o log de hoje? Só vale o que já foi verificado.
    fn falta_em(&self, categoria: &str) -> bool {
        let ramo = self.lista.ramo(categoria);
        self.itens.iter().any(|i| {
            let dentro = i
                .favorito
                .categoria
                .as_ref()
                .is_some_and(|c| ramo.contains(c));
            dentro && self.resposta(i).is_some_and(|r| falta(r.situacao))
        })
    }

    fn linha_da_categoria(&self, ui: &mut Ui, c: &Categoria, nivel: usize, d: &mut Desenho) {
        let cores = tema::cores(ui);
        let seta = if c.recolhida { "▸" } else { "▾" };
        let alerta = c.recolhida && self.falta_em(&c.id);
        let direita = alerta.then_some(("⚠", cores.erro));
        let id = Id::unique(("categoria", &c.id));
        let com_mais = !self.so_leitura && nivel + 1 < NIVEIS;
        let folga = if com_mais { LARGURA_DO_MAIS } else { 0.0 };
        let seta = Some((seta, cores.fraca));
        let r = linha_com_cor(ui, id, nivel, seta, &c.nome, cores.fraca, (direita, folga));
        if com_mais && mais(ui, id, &r, &c.nome) {
            d.pedido = Some(Clique::NovaCategoria(Some(c.id.clone())));
        }
        if r.drag_started() {
            d.pegou = Some(Alca::Categoria(c.id.clone()));
        }
        d.linhas.push(Linha {
            onde: r.rect,
            quem: Quem::Categoria(c.id.clone()),
        });
        // O segundo clique de um duplo não desfaz o primeiro.
        if r.clicked() && !r.double_clicked() && !r.triple_clicked() {
            d.pedido = Some(Clique::Recolher(c.id.clone(), !c.recolhida));
        }
        r.context_menu(|ui| {
            let ha_logs = Button::new("Abrir todos os de hoje");
            if ui.add_enabled(self.logs_em(&c.id) > 0, ha_logs).clicked() {
                d.pedido = Some(Clique::AbrirTodos(c.id.clone()));
            }
            if !self.so_leitura {
                ui.separator();
                if ui.button("Adicionar favorito aqui…").clicked() {
                    d.pedido = Some(Clique::Adicionar(Some(c.id.clone())));
                }
                if ui.button("Adicionar vários de uma pasta…").clicked() {
                    d.pedido = Some(Clique::AdicionarVarios(Some(c.id.clone())));
                }
                if nivel + 1 < NIVEIS && ui.button("Nova subcategoria…").clicked() {
                    d.pedido = Some(Clique::NovaCategoria(Some(c.id.clone())));
                }
                if ui.button("Renomear…").clicked() {
                    d.pedido = Some(Clique::Renomear(c.id.clone()));
                }
                ui.menu_button("Mover para", |ui| {
                    let lugares = self.lugares_para(&c.id);
                    if let Some(para) = escolher_lugar(ui, lugares, &c.dentro_de) {
                        d.pedido = Some(Clique::MoverCategoria(c.id.clone(), para));
                    }
                });
                let ha_irmas = self.lista.dentro_de(c.dentro_de.as_deref()).count() > 1;
                let agrupar = Button::new("Agrupar com outras…");
                if ui.add_enabled(ha_irmas, agrupar).clicked() {
                    d.pedido = Some(Clique::Agrupar(c.id.clone()));
                }
                ui.separator();
                if ui.button("Excluir…").clicked() {
                    d.pedido = Some(Clique::Excluir(c.id.clone()));
                }
            }
        });
        if alerta {
            r.on_hover_text("Há logs não encontrados aqui.");
        }
    }

    fn linha_do_favorito(
        &self,
        ui: &mut Ui,
        i: &Item,
        nivel: usize,
        abertos: &[String],
        d: &mut Desenho,
    ) {
        let cores = tema::cores(ui);
        let f = &i.favorito;
        let resposta = self.resposta(i);
        let caminho = resposta
            .as_ref()
            .and_then(|r| r.nome.as_ref())
            .map(|n| f.pasta.join(n));
        let aberto = caminho.is_some_and(|c| abertos.contains(&normal(&c)));
        let mut simbolo = match &resposta {
            Some(r) => sinal(r.situacao, cores),
            None => Some(("⚠", cores.erro)),
        };
        if aberto {
            simbolo = Some(("●", cores.ativo));
        } else if self.esperando.as_ref() == Some(&f.id) {
            simbolo = Some(("…", cores.ativo));
        }
        let vermelho = resposta.as_ref().is_none_or(|r| falta(r.situacao));
        let cor = if vermelho { cores.erro } else { cores.texto };
        let id = Id::unique(("favorito", &f.id));
        let r = linha_com_cor(ui, id, nivel, simbolo, &f.nome, cor, (None, 0.0));
        if r.drag_started() {
            d.pegou = Some(Alca::Favorito(f.id.clone()));
        }
        d.linhas.push(Linha {
            onde: r.rect,
            quem: Quem::Favorito {
                id: f.id.clone(),
                categoria: f.categoria.clone(),
            },
        });
        let com_o_mouse = r.clicked_by(PointerButton::Primary);
        if r.double_clicked() || r.clicked() && !com_o_mouse {
            // O teclado volta para o texto que vai aparecer.
            r.surrender_focus();
            d.pedido = Some(Clique::Abrir(f.id.clone()));
        } else if com_o_mouse {
            r.request_focus();
        }
        r.context_menu(|ui| {
            // O mesmo que o clique duplo, para quem procura no menu.
            let abrir = match &i.alvo {
                Ok(a) if a.modelo.formato().is_some() => {
                    let nome = resposta.as_ref().and_then(|r| r.nome.clone());
                    let nome = nome.unwrap_or_else(|| a.modelo.nome_em((self.hoje)()));
                    format!("Abrir log de hoje ({nome})")
                }
                _ => "Abrir".into(),
            };
            if ui.button(abrir).clicked() {
                d.pedido = Some(Clique::Abrir(f.id.clone()));
            }
            if let Ok(a) = &i.alvo
                && a.modelo.formato().is_some()
            {
                ui.menu_button("Dias anteriores", |ui| {
                    let outros = self.conferente.outros(a, (self.hoje)());
                    if outros.is_empty() {
                        ui.weak("Nenhum outro dia encontrado.");
                    }
                    for (dia, nome) in outros.iter().take(DIAS_NO_MENU) {
                        if ui.button(dia.to_string()).clicked() {
                            d.pedido = Some(Clique::AbrirOutroDia(a.pasta.join(nome)));
                            ui.close();
                        }
                    }
                });
            }
            if ui.button("Verificar agora").clicked() {
                d.pedido = Some(Clique::Verificar(f.id.clone()));
            }
            if self.so_leitura {
                return;
            }
            ui.separator();
            if ui.button("Editar…").clicked() {
                d.pedido = Some(Clique::Editar(f.id.clone()));
            }
            ui.menu_button("Mover para", |ui| {
                if let Some(para) = escolher_lugar(ui, self.lugares(), &f.categoria) {
                    d.pedido = Some(Clique::Mover(f.id.clone(), para));
                }
            });
            if ui.button("Remover…").clicked() {
                d.pedido = Some(Clique::Remover(f.id.clone()));
            }
        });
        r.on_hover_ui(|ui| self.dica(ui, i, resposta.as_ref()));
    }

    /// Todas as categorias, como `Produção › Loja 01`.
    fn lugares(&self) -> Vec<(Option<String>, String)> {
        fn descer(
            l: &Lista,
            de: Option<&str>,
            antes: &str,
            saida: &mut Vec<(Option<String>, String)>,
        ) {
            for c in l.dentro_de(de) {
                let nome = format!("{antes}{}", c.nome);
                saida.push((Some(c.id.clone()), nome.clone()));
                descer(l, Some(&c.id), &format!("{nome} › "), saida);
            }
        }
        let mut saida = vec![(None, SEM_CATEGORIA.to_owned())];
        descer(&self.lista, None, "", &mut saida);
        saida
    }

    /// Aonde uma categoria pode ir com tudo o que há dentro dela.
    fn lugares_para(&self, id: &str) -> Vec<(Option<String>, String)> {
        let (ramo, altura) = (self.lista.ramo(id), self.altura_de(id));
        let mut lugares = self.lugares();
        lugares[0].1 = NIVEL_PRINCIPAL.into();
        lugares.retain(|(para, _)| {
            let cabe = |p: &String| !ramo.contains(p) && self.nivel_de(p) + 1 + altura <= NIVEIS;
            para.as_ref().is_none_or(cabe)
        });
        lugares
    }

    /// Diz o que se sabe do log de hoje, e só isso.
    fn dica(&self, ui: &mut Ui, i: &Item, r: Option<&Resposta>) {
        let cores = tema::cores(ui);
        let (alvo, r) = match (&i.alvo, r) {
            (Ok(a), Some(r)) => (a, r),
            (Err(e), _) => {
                ui.colored_label(cores.erro, *e);
                return;
            }
            _ => return,
        };
        let hoje = (self.hoje)();
        let nome = r.nome.clone().unwrap_or_else(|| alvo.modelo.nome_em(hoje));
        match r.situacao {
            Situacao::Encontrado => {
                ui.label(nome);
            }
            Situacao::Verificando => {
                ui.label(nome);
                ui.weak("Verificando…");
            }
            Situacao::NaoEncontrado => {
                ui.colored_label(cores.erro, "⚠ Log não encontrado");
                ui.label(nome);
                if let Some((dia, _)) = self.conferente.outros(alvo, hoje).first() {
                    ui.label(format!("O mais recente é o de {dia}."));
                }
            }
            Situacao::Falhou(f) => {
                let cor = if falta(r.situacao) {
                    cores.erro
                } else {
                    cores.texto
                };
                ui.colored_label(cor, falhou(f, &alvo.pasta));
                ui.label(nome);
            }
        }
        ui.weak(alvo.pasta.display().to_string());
        if let (Some(q), false) = (r.quando, r.situacao == Situacao::Verificando) {
            let minutos = q.elapsed().as_secs() / 60;
            ui.weak(match minutos {
                0 => "Verificado há menos de 1 minuto.".into(),
                1 => "Verificado há 1 minuto.".into(),
                n => format!("Verificado há {n} minutos."),
            });
        }
    }

    pub(super) fn verificar_tudo(&self) {
        for a in self.itens.iter().filter_map(|i| i.alvo.as_ref().ok()) {
            self.conferente.ja(&a.pasta);
        }
    }

    fn atender(&mut self, ctx: &egui::Context, c: Clique) {
        ctx.request_repaint();
        match c {
            Clique::Abrir(id) => self.clicar(&id),
            Clique::Verificar(id) => {
                if let Some(Ok(a)) = self.item(&id).map(|i| &i.alvo) {
                    self.conferente.ja(&a.pasta);
                }
            }
            Clique::Editar(id) => {
                let f = self.item(&id).map(|i| Formulario::de(&i.favorito));
                self.formulario = f.or(self.formulario.take());
            }
            Clique::Remover(id) => self.confirmar = Some(Confirmar::Favorito(id)),
            Clique::Excluir(id) => self.confirmar = Some(Confirmar::Categoria(id)),
            Clique::Mover(id, para) => self.mudar(Mudanca::MoverFavorito {
                id,
                para,
                antes_de: None,
            }),
            Clique::Recolher(id, sim) if self.so_leitura => {
                self.lista.aplicar(&Mudanca::Recolher(id, sim));
            }
            Clique::Recolher(id, sim) => self.mudar(Mudanca::Recolher(id, sim)),
            Clique::Adicionar(categoria) => {
                self.formulario = Some(Formulario::vazio(categoria));
            }
            Clique::AdicionarVarios(categoria) => self.varios = Some(Varios::novo(categoria)),
            Clique::AbrirOutroDia(caminho) => self.abrir.push(caminho),
            Clique::AbrirTodos(id) if self.logs_em(&id) > MUITOS_LOGS => {
                self.confirmar = Some(Confirmar::AbrirTodos(id));
            }
            Clique::AbrirTodos(id) => self.abrir_a_categoria(&id),
            Clique::MoverCategoria(id, para) => self.mudar(Mudanca::MoverCategoria {
                id,
                para,
                antes_de: None,
            }),
            Clique::Agrupar(id) => self.agrupar = Some(Agrupar::novo(id)),
            Clique::NovaCategoria(dentro_de) => {
                self.categoria = Some(NomeDaCategoria {
                    id: None,
                    dentro_de,
                    nome: String::new(),
                    focar: true,
                });
            }
            Clique::Renomear(id) => {
                let nome = self.lista.categoria(&id).map(|c| c.nome.clone());
                self.categoria = Some(NomeDaCategoria {
                    id: Some(id),
                    dentro_de: None,
                    nome: nome.unwrap_or_default(),
                    focar: true,
                });
            }
        }
    }

    pub(super) fn dialogos(&mut self, ctx: &egui::Context) {
        self.dialogo_sem_log(ctx);
        self.dialogo_de_confirmar(ctx);
        self.dialogo_da_categoria(ctx);
        self.dialogo_de_agrupar(ctx);
        self.dialogo_do_formulario(ctx);
        self.dialogo_de_varios(ctx);
        self.dialogo_da_categoria_aberta(ctx);
    }

    fn dialogo_sem_log(&mut self, ctx: &egui::Context) {
        let Some(id) = self.sem_log.as_ref().map(|s| s.id.clone()) else {
            return;
        };
        let hoje = (self.hoje)();
        let Some(i) = self.item(&id) else {
            self.sem_log = None;
            return;
        };
        let mut fechar = ctx.input_mut(|e| e.consume_key(Modifiers::NONE, Key::Escape));
        let mut de_novo = false;
        let mut outro = None;
        let mut hoje_apareceu = false;
        dialogo(ctx, "O log de hoje não abriu", |ui| {
            let (alvo, r) = match (&i.alvo, self.resposta(i)) {
                (Ok(a), Some(r)) => (a, r),
                (Err(e), _) => {
                    ui.label(*e);
                    fechar |= ui.button("Fechar").clicked();
                    return;
                }
                _ => return,
            };
            let nome = alvo.modelo.nome_em(hoje);
            match r.situacao {
                Situacao::Encontrado => hoje_apareceu = true,
                Situacao::Verificando => {
                    ui.label("Verificando…");
                }
                Situacao::NaoEncontrado if alvo.modelo.formato().is_some() => {
                    ui.label(format!("O log de hoje, {hoje}, ainda não existe:"));
                }
                Situacao::NaoEncontrado => {
                    ui.label("Este log não existe:");
                }
                Situacao::Falhou(f) => {
                    ui.label(falhou(f, &alvo.pasta));
                }
            }
            ui.strong(nome);
            ui.weak(alvo.pasta.display().to_string());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let outros = self.conferente.outros(alvo, hoje);
                if r.situacao == Situacao::NaoEncontrado
                    && let Some((dia, nome)) = outros.first()
                    && ui.button(format!("Abrir o de {dia}")).clicked()
                {
                    outro = Some(alvo.pasta.join(nome));
                }
                let botao = ui.add_enabled(!r.conferindo, Button::new("Verificar de novo"));
                de_novo = botao.clicked();
                fechar |= ui.button("Fechar").clicked();
            });
        });
        if hoje_apareceu || de_novo {
            self.clicar(&id);
        } else if let Some(c) = outro {
            self.abrir.push(c);
            self.sem_log = None;
        } else if fechar {
            self.sem_log = None;
        }
    }

    fn dialogo_de_confirmar(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirmar else {
            return;
        };
        let mut cancelar = ctx.input_mut(|e| e.consume_key(Modifiers::NONE, Key::Escape));
        let mut feito = None;
        let mut abrir = None;
        match c {
            Confirmar::AbrirTodos(id) => {
                let Some(categoria) = self.lista.categoria(id) else {
                    self.confirmar = None;
                    return;
                };
                let n = self.logs_em(id);
                dialogo(ctx, &format!("Abrir {n} logs?"), |ui| {
                    ui.strong(&categoria.nome);
                    ui.label("Cada um abre em uma aba. Muitas abas usam mais memória.");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(format!("Abrir os {n}")).clicked() {
                            abrir = Some(id.clone());
                        }
                        cancelar |= ui.button("Cancelar").clicked();
                    });
                });
            }
            Confirmar::Favorito(id) => {
                let Some(i) = self.item(id) else {
                    self.confirmar = None;
                    return;
                };
                dialogo(ctx, "Remover dos favoritos?", |ui| {
                    ui.strong(&i.favorito.nome);
                    ui.label("O arquivo do log não é apagado.");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Remover").clicked() {
                            feito = Some(Mudanca::Remover(id.clone()));
                        }
                        cancelar |= ui.button("Cancelar").clicked();
                    });
                });
            }
            Confirmar::Categoria(id) => {
                let Some(categoria) = self.lista.categoria(id) else {
                    self.confirmar = None;
                    return;
                };
                let ramo = self.lista.ramo(id);
                let subs = ramo.len() - 1;
                let todos = self.lista.favoritos.iter();
                let dentro = |f: &&Favorito| f.categoria.as_ref().is_some_and(|c| ramo.contains(c));
                let favoritos = todos.filter(dentro).count();
                let excluir = |tudo| Mudanca::Excluir {
                    id: id.clone(),
                    tudo,
                };
                dialogo(ctx, "Excluir a categoria?", |ui| {
                    ui.strong(&categoria.nome);
                    ui.label(o_que_ha(favoritos, subs));
                    ui.label("Nenhum arquivo de log é apagado.");
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if favoritos + subs == 0 {
                            if ui.button("Excluir").clicked() {
                                feito = Some(excluir(true));
                            }
                        } else {
                            let fora = categoria.dentro_de.as_deref();
                            let fora = fora.and_then(|f| self.lista.categoria(f));
                            let onde = fora.map_or("fora dela", |f| &f.nome);
                            if ui
                                .button(format!("Manter o conteúdo em “{onde}”"))
                                .clicked()
                            {
                                feito = Some(excluir(false));
                            }
                            if ui.button("Excluir tudo").clicked() {
                                feito = Some(excluir(true));
                            }
                        }
                        cancelar |= ui.button("Cancelar").clicked();
                    });
                });
            }
        }
        if let Some(id) = abrir {
            self.confirmar = None;
            self.abrir_a_categoria(&id);
        } else if let Some(m) = feito {
            self.confirmar = None;
            self.mudar(m);
        } else if cancelar {
            self.confirmar = None;
        }
    }

    fn dialogo_da_categoria(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.categoria else {
            return;
        };
        let (mut ok, mut cancelar) = enter_e_esc(ctx);
        let titulo = match (&c.id, &c.dentro_de) {
            (Some(_), _) => "Renomear a categoria",
            (None, Some(_)) => "Nova subcategoria",
            (None, None) => "Nova categoria",
        };
        let fora = c.dentro_de.as_ref().and_then(|f| self.lista.categoria(f));
        dialogo(ctx, titulo, |ui| {
            if let Some(f) = fora {
                ui.weak(format!("Dentro de “{}”", f.nome));
            }
            let campo = ui.add(
                TextEdit::singleline(&mut c.nome)
                    .hint_text("Nome")
                    .desired_width(260.0),
            );
            if std::mem::take(&mut c.focar) {
                campo.request_focus();
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let pode = !c.nome.trim().is_empty();
                ok |= ui.add_enabled(pode, Button::new("Salvar")).clicked();
                ok &= pode;
                cancelar |= ui.button("Cancelar").clicked();
            });
        });
        if ok && let Some(c) = self.categoria.take() {
            // A nova precisa aparecer.
            if let Some(f) = c.dentro_de.as_ref().and_then(|f| self.lista.categoria(f))
                && f.recolhida
            {
                self.mudar(Mudanca::Recolher(f.id.clone(), false));
            }
            self.mudar(match c.id {
                Some(id) => Mudanca::Renomear(id, c.nome),
                None => Mudanca::Criar(Categoria::nova(&c.nome, c.dentro_de)),
            });
        } else if cancelar {
            self.categoria = None;
        }
    }

    fn dialogo_do_formulario(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.formulario.take() else {
            return;
        };
        let (enter, mut cancelar) = enter_e_esc(ctx);
        let mut ok = enter;
        let mut escolher = false;
        let titulo = if f.id.is_some() {
            "Editar favorito"
        } else {
            "Adicionar aos favoritos"
        };
        dialogo(ctx, titulo, |ui| {
            let novo = f.favorito();
            f.campos(ui, &self.lugares(), &mut escolher);
            // Altura fixa: a resposta da pasta não pode tirar o Salvar de baixo do mouse.
            ui.vertical(|ui| {
                ui.set_min_height(ALTURA_DA_PREVIA);
                self.previa(ui, &mut f, &novo);
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let pode = novo.is_ok() && !self.so_leitura;
                ok |= ui.add_enabled(pode, Button::new("Salvar")).clicked();
                ok &= pode;
                cancelar |= ui.button("Cancelar").clicked();
            });
        });
        if escolher {
            self.escolher_no_windows(ctx, false);
        }
        if ok && let Ok(novo) = f.favorito() {
            let editando = f.id.is_some();
            self.mudar(if editando {
                Mudanca::Editar(novo)
            } else {
                Mudanca::Incluir(vec![novo])
            });
            return;
        }
        if cancelar {
            return;
        }
        // O diálogo do Windows trouxe um arquivo para este formulário.
        let escolhido = self
            .escolhido
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(c) = escolhido
            && let (Some(pasta), Some(nome)) = (c.parent(), c.file_name())
        {
            f.usar_arquivo(pasta, &nome.to_string_lossy());
        }
        self.formulario = Some(f);
    }

    /// Mostra o que abriria hoje, antes de salvar.
    fn previa(&self, ui: &mut Ui, f: &mut Formulario, novo: &Result<Favorito, &'static str>) {
        let cores = tema::cores(ui);
        let novo = match novo {
            Ok(n) => n,
            Err(e) => {
                ui.weak(*e);
                return;
            }
        };
        let Ok(modelo) = novo.modelo() else {
            return;
        };
        let igual = |i: &&Item| {
            i.favorito.id != novo.id
                && normal(&i.favorito.pasta) == normal(&novo.pasta)
                && i.favorito.modelo.to_lowercase() == novo.modelo.to_lowercase()
        };
        if let Some(i) = self.itens.iter().find(igual) {
            ui.weak(format!(
                "Já está nos favoritos, como “{}”.",
                i.favorito.nome
            ));
        }
        let hoje = (self.hoje)();
        let abriria = format!("Hoje abriria: {}", modelo.nome_em(hoje));
        let Some(alvo) = f.alvo_conferido() else {
            ui.label(abriria);
            if ui.button("Verificar se existe").clicked() {
                f.conferir();
                self.conferente.ja(&novo.pasta);
            }
            return;
        };
        match self
            .conferente
            .resposta(&alvo, hoje, Instant::now())
            .situacao
        {
            Situacao::Encontrado => {
                ui.colored_label(cores.ao_vivo, format!("✔ {abriria}"));
            }
            Situacao::NaoEncontrado => {
                ui.colored_label(cores.erro, format!("⚠ {abriria} (não encontrado)"));
            }
            Situacao::Verificando => {
                ui.label(format!("{abriria} (verificando…)"));
            }
            Situacao::Falhou(e) => {
                ui.label(abriria);
                ui.colored_label(cores.pausado, falhou(e, &alvo.pasta));
            }
        }
    }
}

impl Formulario {
    fn vazio(categoria: Option<String>) -> Self {
        Self {
            id: None,
            nome: String::new(),
            categoria,
            pasta: String::new(),
            modelo: String::new(),
            formato: Formato::PADRAO,
            conferido: None,
            ambiguo: false,
            focar: true,
        }
    }

    fn de(f: &Favorito) -> Self {
        let mut novo = Self {
            id: Some(f.id.clone()),
            nome: f.nome.clone(),
            categoria: f.categoria.clone(),
            pasta: f.pasta.display().to_string(),
            modelo: f.modelo.clone(),
            formato: f
                .data
                .as_deref()
                .and_then(Formato::ler)
                .unwrap_or(Formato::PADRAO),
            ..Self::vazio(None)
        };
        novo.conferir();
        novo
    }

    fn usar_arquivo(&mut self, pasta: &Path, nome: &str) {
        let sugestoes = Modelo::sugerir(nome);
        // A última é sempre o nome fixo.
        self.ambiguo = sugestoes.len() > 2;
        let modelo = &sugestoes[0];
        if self.nome.trim().is_empty() {
            self.nome = nome_sugerido(pasta, modelo);
        }
        self.pasta = pasta.display().to_string();
        self.modelo = modelo.texto().into();
        self.formato = modelo.formato().unwrap_or(Formato::PADRAO);
        self.conferir();
    }

    fn escrito(&self) -> (String, String) {
        (self.pasta.clone(), self.modelo.clone())
    }

    /// O caminho está completo: já dá para perguntar ao disco.
    fn conferir(&mut self) {
        self.conferido = Some(self.escrito());
    }

    fn favorito(&self) -> Result<Favorito, &'static str> {
        let pasta = PathBuf::from(self.pasta.trim().trim_matches('"'));
        if !pasta.is_absolute() {
            return Err(r"Escreva a pasta inteira, como C:\logs ou \\servidor\logs.");
        }
        let modelo = Modelo::novo(&self.modelo, Some(self.formato))?;
        if self.nome.trim().is_empty() {
            return Err("Dê um nome ao favorito.");
        }
        let mut f = Favorito::novo(&self.nome, self.categoria.clone(), pasta, &modelo);
        if let Some(id) = &self.id {
            f.id.clone_from(id);
        }
        Ok(f)
    }

    fn alvo_conferido(&self) -> Option<Alvo> {
        if self.conferido.as_ref() != Some(&self.escrito()) {
            return None;
        }
        let f = self.favorito().ok()?;
        Some(Alvo {
            modelo: f.modelo().ok()?,
            pasta: f.pasta,
        })
    }

    fn campos(&mut self, ui: &mut Ui, lugares: &[(Option<String>, String)], escolher: &mut bool) {
        if self.id.is_none() && ui.button("Escolher um arquivo…").clicked() {
            *escolher = true;
        }
        ui.add_space(4.0);
        egui::Grid::new("favorito")
            .num_columns(2)
            .spacing(vec2(10.0, 8.0))
            .show(ui, |ui| {
                let campo = |ui: &mut Ui, texto: &mut String, dica: &str| {
                    ui.add(
                        TextEdit::singleline(texto)
                            .hint_text(dica)
                            .margin(vec2(8.0, 5.0))
                            .desired_width(330.0),
                    )
                };
                ui.label("Nome");
                let nome = campo(ui, &mut self.nome, "Loja 01 - agente");
                if std::mem::take(&mut self.focar) {
                    nome.request_focus();
                }
                ui.end_row();
                ui.label("Categoria");
                escolher_categoria(ui, &mut self.categoria, lugares);
                ui.end_row();
                ui.label("Pasta");
                campo(ui, &mut self.pasta, r"\\servidor\logs");
                ui.end_row();
                ui.label("Arquivo");
                campo(ui, &mut self.modelo, "app.{data}.log");
                ui.end_row();
                if self.modelo.contains(DATA) {
                    ui.label("Data");
                    egui::ComboBox::from_id_salt("formato")
                        .selected_text(self.formato.to_string())
                        .show_ui(ui, |ui| {
                            for f in Formato::todos() {
                                ui.selectable_value(&mut self.formato, f, f.to_string());
                            }
                        });
                    ui.end_row();
                }
            });
        if self.ambiguo && self.modelo.contains(DATA) {
            ui.weak("O dia e o mês podem estar trocados neste nome. Confira o campo Data.");
        } else if !self.modelo.contains(DATA) && !self.modelo.is_empty() {
            ui.weak("Nome fixo. Para um log diário, escreva {data} no lugar da data.");
        }
    }
}

/// O submenu de "Mover para".
fn escolher_lugar(
    ui: &mut Ui,
    lugares: Vec<(Option<String>, String)>,
    atual: &Option<String>,
) -> Option<Option<String>> {
    let mut escolhido = None;
    egui::ScrollArea::vertical()
        .max_height(ALTURA_DOS_LUGARES)
        .show(ui, |ui| {
            for (id, nome) in lugares {
                if ui.selectable_label(id == *atual, nome).clicked() {
                    escolhido = Some(id);
                    ui.close();
                }
            }
        });
    escolhido
}

fn escolher_categoria(
    ui: &mut Ui,
    categoria: &mut Option<String>,
    lugares: &[(Option<String>, String)],
) {
    let atual = lugares.iter().find(|l| l.0 == *categoria);
    egui::ComboBox::from_id_salt("categoria")
        .selected_text(atual.map_or(SEM_CATEGORIA, |l| &l.1))
        .width(330.0)
        .show_ui(ui, |ui| {
            for (id, nome) in lugares {
                ui.selectable_value(categoria, id.clone(), nome);
            }
        });
}

fn o_que_ha(favoritos: usize, subs: usize) -> String {
    let um = |n: usize, nome: &str| match n {
        0 => None,
        1 => Some(format!("1 {nome}")),
        n => Some(format!("{n} {nome}s")),
    };
    match (um(favoritos, "favorito"), um(subs, "subcategoria")) {
        (None, None) => "Ela está vazia.".into(),
        (Some(a), None) | (None, Some(a)) => format!("Dentro dela: {a}."),
        (Some(a), Some(b)) => format!("Dentro dela: {a} e {b}."),
    }
}

fn enter_e_esc(ctx: &egui::Context) -> (bool, bool) {
    ctx.input_mut(|i| {
        let enter = i.consume_key(Modifiers::NONE, Key::Enter);
        (enter, i.consume_key(Modifiers::NONE, Key::Escape))
    })
}

fn dialogo(ctx: &egui::Context, titulo: &str, conteudo: impl FnOnce(&mut Ui)) {
    egui::Window::new(titulo)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_TOP, vec2(0.0, 80.0))
        .show(ctx, conteudo);
}

type Sinal<'a> = Option<(&'a str, Color32)>;

fn linha(
    ui: &mut Ui,
    id: Id,
    nivel: usize,
    simbolo: Sinal<'_>,
    nome: &str,
    fraco: bool,
    direita: Sinal<'_>,
) -> egui::Response {
    let c = tema::cores(ui);
    let cor = if fraco { c.fraca } else { c.texto };
    linha_com_cor(ui, id, nivel, simbolo, nome, cor, (direita, 0.0))
}

/// O + na ponta da linha de uma categoria. Devolve se alguém clicou nele.
fn mais(ui: &mut Ui, id: Id, linha: &egui::Response, nome: &str) -> bool {
    let mut onde = linha.rect;
    onde.set_left(onde.right() - LARGURA_DO_MAIS);
    // Também fica com o arrasto, que senão levaria a categoria.
    let r = ui.interact(onde, id.with("mais"), Sense::click_and_drag());
    let texto = format!("Adicionar subcategoria em {nome}");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &texto));
    if ui.is_rect_visible(onde) {
        let c = tema::cores(ui);
        let cor = if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(onde, 4.0, c.sobre);
            c.ativo
        } else if linha.contains_pointer() {
            c.texto
        } else {
            c.fraca
        };
        let fonte = FontId::proportional(16.0);
        ui.painter()
            .text(onde.center(), Align2::CENTER_CENTER, "+", fonte, cor);
    }
    let clicou = r.clicked();
    r.on_hover_text(texto);
    clicou
}

fn recuo(nivel: usize) -> f32 {
    let inteiros = nivel.min(NIVEIS_COM_RECUO);
    inteiros as f32 * RECUO + (nivel - inteiros) as f32 * RECUO_MENOR
}

fn linha_com_cor(
    ui: &mut Ui,
    id: Id,
    nivel: usize,
    simbolo: Sinal<'_>,
    nome: &str,
    cor: Color32,
    // O sinal da ponta e quanto deixar livre depois dele.
    (direita, folga): (Sinal<'_>, f32),
) -> egui::Response {
    let c = tema::cores(ui);
    let (_, onde) = ui.allocate_space(vec2(ui.available_width(), ALTURA_DA_LINHA));
    let r = ui.interact(onde, id, Sense::click_and_drag());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, nome));
    if !ui.is_rect_visible(onde) {
        return r;
    }
    let pintor = ui.painter().with_clip_rect(onde.intersect(ui.clip_rect()));
    if r.hovered() || r.has_focus() {
        pintor.rect_filled(onde, 4.0, c.sobre);
    }
    let fonte = FontId::proportional(14.0);
    let esquerda = onde.left() + 4.0 + recuo(nivel);
    if let Some((s, cor)) = simbolo {
        let meio = egui::pos2(esquerda + 8.0, onde.center().y);
        let tamanho = if matches!(s, "▸" | "▾" | "●") {
            18.0
        } else {
            13.0
        };
        pintor.text(
            meio,
            Align2::CENTER_CENTER,
            s,
            FontId::proportional(tamanho),
            cor,
        );
    }
    let mut limite = onde.right() - folga.max(6.0);
    if let Some((s, cor)) = direita {
        let lugar = egui::pos2(limite, onde.center().y);
        let r = pintor.text(lugar, Align2::RIGHT_CENTER, s, fonte.clone(), cor);
        limite = r.left() - 6.0;
    }
    let inicio = esquerda + 20.0;
    let mut job = LayoutJob::simple_singleline(nome.to_owned(), fonte, cor);
    job.wrap.max_width = (limite - inicio).max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let texto = pintor.layout_job(job);
    let y = onde.center().y - texto.size().y / 2.0;
    let cortado = texto.elided;
    pintor.galley(egui::pos2(inicio, y), texto, cor);
    if cortado { r.on_hover_text(nome) } else { r }
}
