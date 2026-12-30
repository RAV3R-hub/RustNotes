//! O menu no alto da janela, com o mouse e com o teclado.

use eframe::egui::containers::menu::{MenuBar, MenuButton, MenuConfig, MenuState, SubMenuButton};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align2, Button, Event, FocusDirection, Id, Key, Modifiers, Popup, RichText, ScrollArea,
    Stroke, TextFormat, TextureHandle, TextureOptions, Ui, vec2,
};
use rustnotes_core::document::{Direcao, Passo};
use rustnotes_core::encoding::TextEncoding;
use rustnotes_core::preferencias::Tema;

use super::{CODIFICACOES, Janela, NUMERAR, nome_da_codificacao, tema};
use crate::icone;
use crate::leitura::{AoVivo, Comando, Pedido, ResumoDaEdicao, Tela};
use crate::viewer::Nav;

pub(super) const ALTURA: f32 = 30.0;
pub(super) const REPOSITORIO: &str = "https://github.com/RAV3R-hub/RustNotes";
/// Onde contar um erro ou pedir uma melhoria.
pub(super) const RELATOS: &str = "https://github.com/RAV3R-hub/RustNotes/issues";

const SOBRE_LARGURA: f32 = 540.0;
const SOBRE_ICONE: f32 = 48.0;
const O_QUE_FAZ: [&str; 6] = [
    "Buscar e filtrar por texto, período, PID, thread e sessão",
    "Extrair o resultado dos filtros para um novo arquivo",
    "Acompanhar o log ao vivo, enquanto ele é gravado",
    "Abrir logs compactados em .zip, .gz, .tar e .7z",
    "Organizar seus logs em favoritos e abrir o do dia",
    "Editar e salvar: todo arquivo abre só para leitura, até você permitir a edição",
];

/// O nome, a letra que abre com `Alt` e a posição dela no nome.
const MENUS: [(&str, Key, usize); 6] = [
    ("Arquivo", Key::A, 0),
    ("Editar", Key::E, 0),
    ("Localizar", Key::L, 0),
    ("Exibir", Key::X, 1),
    ("Favoritos", Key::F, 0),
    ("?", Key::Questionmark, 0),
];

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Acao {
    Abrir,
    Recarregar,
    Salvar,
    SalvarComo,
    ArquivosDoPacote,
    Extrair,
    FecharAba,
    Sair,
    PermitirEdicao,
    Desfazer,
    Refazer,
    Recortar,
    Colar,
    Excluir,
    Copiar,
    SelecionarTudo,
    Buscar,
    Proxima,
    Anterior,
    LimparBusca,
    Filtrar,
    LimparFiltros,
    IrPara,
    Inicio,
    Fim,
    AoVivo,
    Numerar,
    Codificacao(TextEncoding),
    Tema(Tema),
    ProximaAba,
    AbaAnterior,
    Favoritos,
    Favoritar,
    NovoFavorito,
    VariosFavoritos,
    NovaCategoria,
    VerificarFavoritos,
    Relatar,
    Sobre,
}

/// O que há na tela, para saber o que se aplica.
struct Situacao {
    aberto: bool,
    com_caminho: bool,
    pacote: bool,
    ao_vivo: Option<AoVivo>,
    numerar: bool,
    codificacao: Option<TextEncoding>,
    filtro: bool,
    extrair: bool,
    busca: bool,
    selecao: bool,
    pode_editar: bool,
    edicao: Option<ResumoDaEdicao>,
    /// O cursor está na tela.
    escreve: bool,
    abas: usize,
    aba_vazia: bool,
    favoritos: bool,
    favoritos_so_leitura: bool,
}

#[derive(Default)]
pub(super) struct Menu {
    /// Os botões do último quadro.
    botoes: Vec<Id>,
    /// `Alt` está apertado, e nada mais aconteceu desde então.
    so_alt: bool,
    /// Aberto pelo teclado: o primeiro item precisa do foco.
    focar_primeiro: bool,
    pub sobre: bool,
    /// Só existe enquanto o Sobre está aberto.
    icone: Option<TextureHandle>,
    /// Onde o Sobre ficou no último quadro.
    sobre_onde: Option<egui::Rect>,
}

fn estilo(s: &mut egui::Style) {
    egui::containers::menu::menu_style(s);
    s.spacing.button_padding = vec2(10.0, 4.0);
}

fn popup(botao: Id) -> Id {
    botao.with("popup")
}

impl Menu {
    fn aberto(&self, ctx: &egui::Context) -> Option<usize> {
        let aberto = |b: &Id| Popup::is_id_open(ctx, popup(*b));
        self.botoes.iter().position(aberto)
    }

    fn com_foco(&self, ctx: &egui::Context) -> Option<usize> {
        let foco = ctx.memory(|m| m.focused())?;
        self.botoes.iter().position(|b| *b == foco)
    }

    fn abrir(&mut self, ctx: &egui::Context, i: usize) {
        if let Some(b) = self.botoes.get(i) {
            Popup::open_id(ctx, popup(*b));
            self.focar_primeiro = true;
        }
    }

    fn largar(&self, ctx: &egui::Context) {
        Popup::close_all(ctx);
        if let Some(i) = self.com_foco(ctx) {
            ctx.memory_mut(|m| m.surrender_focus(self.botoes[i]));
        }
    }

    /// `Alt` apertado e solto sozinho.
    fn soltou_alt(&mut self, ctx: &egui::Context) -> bool {
        let mut soltou = false;
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    Event::Key {
                        key: Key::AltLeft,
                        pressed,
                        repeat,
                        modifiers,
                        ..
                    } => {
                        if !pressed {
                            soltou = std::mem::take(&mut self.so_alt);
                        } else if !repeat {
                            self.so_alt = !(modifiers.ctrl || modifiers.shift);
                        }
                    }
                    Event::Key { pressed: true, .. }
                    | Event::PointerButton { .. }
                    | Event::MouseWheel { .. }
                    | Event::WindowFocused(_) => self.so_alt = false,
                    _ => {}
                }
            }
        });
        soltou
    }

    /// Antes de desenhar. Devolve se o teclado é do menu neste quadro.
    pub(super) fn teclas(&mut self, ctx: &egui::Context) -> bool {
        let (aberto, com_foco) = (self.aberto(ctx), self.com_foco(ctx));
        if self.soltou_alt(ctx) {
            if aberto.or(com_foco).is_some() {
                self.largar(ctx);
            } else if let Some(b) = self.botoes.first() {
                Popup::close_all(ctx);
                ctx.memory_mut(|m| m.request_focus(*b));
            }
            return true;
        }
        let consumir = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        for (i, (_, letra, _)) in MENUS.iter().enumerate() {
            if consumir(Modifiers::ALT, *letra) {
                // A letra não pode ir parar em um campo de texto.
                ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
                self.abrir(ctx, i);
                return true;
            }
        }
        let Some(atual) = aberto.or(com_foco) else {
            return false;
        };
        // Dentro de um submenu, as setas são dele.
        let submenu = aberto.is_some_and(|i| {
            MenuState::from_id(ctx, popup(self.botoes[i]), |s| s.open_item.is_some())
        });
        let n = self.botoes.len();
        let nada = Modifiers::NONE;
        let vizinho = if submenu {
            None
        } else if consumir(nada, Key::ArrowRight) {
            Some((atual + 1) % n)
        } else if consumir(nada, Key::ArrowLeft) {
            Some((atual + n - 1) % n)
        } else {
            None
        };
        if let Some(i) = vizinho {
            // O egui já leu a seta, e moveria o foco também.
            ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
            if aberto.is_some() {
                self.abrir(ctx, i);
            } else {
                ctx.memory_mut(|m| m.request_focus(self.botoes[i]));
            }
        } else if aberto.is_none() {
            let abre = [Key::ArrowDown, Key::Enter, Key::Space];
            if abre.into_iter().any(|k| consumir(nada, k)) {
                ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
                self.abrir(ctx, atual);
            } else if ctx.input(|i| i.pointer.any_pressed()) {
                self.largar(ctx);
            }
        }
        true
    }
}

/// Os itens de um menu enquanto é desenhado.
struct Itens<'a> {
    pedido: &'a mut Option<Acao>,
    focar: &'a mut bool,
}

impl Itens<'_> {
    fn item(&mut self, ui: &mut Ui, texto: &str, atalho: &str, ativo: bool, acao: Acao) {
        self.botao(ui, Button::new(texto), atalho, ativo, acao);
    }

    fn marcavel(&mut self, ui: &mut Ui, texto: &str, atalho: &str, marcado: bool, acao: Acao) {
        self.botao(ui, Button::selectable(marcado, texto), atalho, true, acao);
    }

    fn botao(&mut self, ui: &mut Ui, botao: Button<'_>, atalho: &str, ativo: bool, acao: Acao) {
        let r = ui.add_enabled(ativo, botao.shortcut_text(atalho));
        if ativo && *self.focar && !ui.is_sizing_pass() {
            *self.focar = false;
            r.request_focus();
        }
        if r.gained_focus() {
            r.scroll_to_me(None);
        }
        if r.clicked() {
            *self.pedido = Some(acao);
            ui.close();
        }
    }
}

fn arquivo(ui: &mut Ui, s: &Situacao, m: &mut Itens<'_>) {
    m.item(ui, "Abrir…", "Ctrl+O", true, Acao::Abrir);
    m.item(ui, "Recarregar", "F5", s.aberto, Acao::Recarregar);
    ui.separator();
    let salvar = s.edicao.is_some_and(|e| !e.salvando);
    m.item(ui, "Salvar", "Ctrl+S", salvar, Acao::Salvar);
    m.item(ui, "Salvar como…", "Ctrl+Shift+S", salvar, Acao::SalvarComo);
    ui.separator();
    m.item(
        ui,
        "Arquivos do pacote",
        "",
        s.pacote,
        Acao::ArquivosDoPacote,
    );
    ui.separator();
    m.item(
        ui,
        "Extrair linhas filtradas…",
        "",
        s.extrair,
        Acao::Extrair,
    );
    ui.separator();
    m.item(ui, "Fechar aba", "Ctrl+W", !s.aba_vazia, Acao::FecharAba);
    m.item(ui, "Sair", "Alt+F4", true, Acao::Sair);
}

fn editar(ui: &mut Ui, s: &Situacao, m: &mut Itens<'_>) {
    let permitir = Button::selectable(s.edicao.is_some(), "Permitir edição");
    m.botao(ui, permitir, "Ctrl+E", s.pode_editar, Acao::PermitirEdicao);
    ui.separator();
    let da_edicao = s.edicao.filter(|_| s.escreve).unwrap_or_default();
    let (desfazer, refazer) = (da_edicao.desfazer, da_edicao.refazer);
    m.item(ui, "Desfazer", "Ctrl+Z", desfazer, Acao::Desfazer);
    m.item(ui, "Refazer", "Ctrl+Y", refazer, Acao::Refazer);
    ui.separator();
    let selecao = s.selecao && s.escreve;
    m.item(ui, "Recortar", "Ctrl+X", selecao, Acao::Recortar);
    m.item(ui, "Copiar", "Ctrl+C", s.selecao, Acao::Copiar);
    m.item(ui, "Colar", "Ctrl+V", s.escreve, Acao::Colar);
    m.item(ui, "Excluir", "Del", selecao, Acao::Excluir);
    ui.separator();
    m.item(
        ui,
        "Selecionar tudo",
        "Ctrl+A",
        s.aberto,
        Acao::SelecionarTudo,
    );
}

fn localizar(ui: &mut Ui, s: &Situacao, m: &mut Itens<'_>) {
    m.item(ui, "Buscar…", "Ctrl+F", s.aberto, Acao::Buscar);
    m.item(ui, "Próxima", "F3", s.busca, Acao::Proxima);
    m.item(ui, "Anterior", "Shift+F3", s.busca, Acao::Anterior);
    m.item(ui, "Limpar busca", "", s.busca, Acao::LimparBusca);
    ui.separator();
    m.item(
        ui,
        "Filtrar linhas…",
        "Ctrl+Shift+F",
        s.aberto,
        Acao::Filtrar,
    );
    m.item(ui, "Limpar filtros", "", s.filtro, Acao::LimparFiltros);
    ui.separator();
    m.item(ui, "Ir para linha…", "Ctrl+G", s.aberto, Acao::IrPara);
    m.item(ui, "Ir ao início", "Ctrl+Home", s.aberto, Acao::Inicio);
    m.item(ui, "Ir ao fim", "Ctrl+End", s.aberto, Acao::Fim);
}

fn exibir(ui: &mut Ui, s: &Situacao, m: &mut Itens<'_>) {
    let vivo = matches!(s.ao_vivo, Some(AoVivo::Ligado | AoVivo::Pausado));
    let botao = Button::selectable(vivo, "Ao vivo");
    m.botao(ui, botao, "Ctrl+L", s.ao_vivo.is_some(), Acao::AoVivo);
    m.item(ui, NUMERAR, "", s.numerar, Acao::Numerar);
    ui.add_enabled_ui(s.codificacao.is_some(), |ui| {
        SubMenuButton::new("Codificação").ui(ui, |ui| {
            for c in CODIFICACOES {
                let atual = s.codificacao == Some(c);
                m.marcavel(ui, nome_da_codificacao(c), "", atual, Acao::Codificacao(c));
            }
        });
    });
    SubMenuButton::new("Tema").ui(ui, |ui| {
        let atual = tema::escolhido(ui.ctx());
        for (t, nome) in tema::TEMAS {
            m.marcavel(ui, nome, "", atual == t, Acao::Tema(t));
        }
    });
    ui.separator();
    let varias = s.abas > 1;
    m.item(ui, "Próxima aba", "Ctrl+Tab", varias, Acao::ProximaAba);
    m.item(
        ui,
        "Aba anterior",
        "Ctrl+Shift+Tab",
        varias,
        Acao::AbaAnterior,
    );
}

fn favoritos(ui: &mut Ui, s: &Situacao, m: &mut Itens<'_>) {
    m.marcavel(
        ui,
        "Barra de favoritos",
        "Ctrl+B",
        s.favoritos,
        Acao::Favoritos,
    );
    ui.separator();
    let muda = !s.favoritos_so_leitura;
    m.item(
        ui,
        "Adicionar este arquivo…",
        "",
        muda && s.com_caminho,
        Acao::Favoritar,
    );
    m.item(ui, "Adicionar favorito…", "", muda, Acao::NovoFavorito);
    m.item(
        ui,
        "Adicionar vários de uma pasta…",
        "",
        muda,
        Acao::VariosFavoritos,
    );
    m.item(ui, "Nova categoria…", "", muda, Acao::NovaCategoria);
    ui.separator();
    m.item(
        ui,
        "Verificar agora",
        "",
        s.favoritos,
        Acao::VerificarFavoritos,
    );
}

fn ajuda(ui: &mut Ui, _: &Situacao, m: &mut Itens<'_>) {
    m.item(
        ui,
        "Relatar um problema ou sugerir…",
        "",
        true,
        Acao::Relatar,
    );
    m.item(ui, "Sobre o RustNotes", "", true, Acao::Sobre);
}

/// O nome, com a letra do `Alt` sublinhada.
fn rotulo(ui: &Ui, i: usize, sublinhar: bool) -> LayoutJob {
    let (nome, _, letra) = MENUS[i];
    let cor = tema::cores(ui).texto;
    let comum = TextFormat::simple(egui::TextStyle::Button.resolve(ui.style()), cor);
    let mut com_risco = comum.clone();
    if sublinhar {
        com_risco.underline = Stroke::new(1.0, cor);
    }
    let mut job = LayoutJob::default();
    job.append(&nome[..letra], 0.0, comum.clone());
    job.append(&nome[letra..=letra], 0.0, com_risco);
    job.append(&nome[letra + 1..], 0.0, comum);
    job
}

impl Janela {
    fn situacao(&self, tela: &Tela) -> Situacao {
        let aba = &self.abas[self.ativa];
        let vista = tela.vista.as_ref().filter(|_| tela.lista.is_none());
        let v = vista.map(|v| &**v);
        let entrada = |v: &crate::leitura::Vista| {
            let pacote = v.pacote.as_ref();
            pacote.is_some_and(|p| p.entrada.is_some())
        };
        Situacao {
            aberto: v.is_some(),
            com_caminho: aba.caminho.is_some(),
            pacote: v.is_some_and(entrada),
            ao_vivo: v
                .filter(|v| v.pacote.is_none() && v.edicao.is_none())
                .map(|v| v.ao_vivo),
            numerar: v.is_some_and(|v| v.pacote.is_none() && v.parada && !v.total.1),
            codificacao: v.filter(|v| v.edicao.is_none()).map(|v| v.codificacao),
            filtro: aba.ha_filtro(v),
            extrair: v.is_some_and(|v| aba.pode_extrair(v)),
            busca: v.is_some() && aba.ha_busca(),
            selecao: v.is_some() && aba.ha_selecao(),
            pode_editar: v.is_some_and(|v| v.pacote.is_none()),
            edicao: v.and(tela.edicao),
            escreve: v.is_some_and(|v| aba.escrevendo(v)),
            abas: self.abas.len(),
            aba_vazia: self.abas.len() == 1 && aba.livre(),
            favoritos: self.painel.aparece(),
            favoritos_so_leitura: self.painel.so_leitura(),
        }
    }

    pub(super) fn barra_do_menu(&mut self, ui: &mut Ui, tela: &Tela, com_teclado: bool) {
        let s = self.situacao(tela);
        let mut pedido = None;
        let mut focar = self.menu.focar_primeiro;
        let sublinhar = com_teclado || ui.input(|i| i.modifiers.alt && !i.modifiers.ctrl);
        let config = MenuConfig::new().style(estilo as fn(&mut egui::Style));
        let barra = MenuBar::new()
            .style(estilo as fn(&mut egui::Style))
            .config(config);
        let botoes = barra.ui(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let conteudos = [arquivo, editar, localizar, exibir, favoritos, ajuda];
            let um = |(i, conteudo): (usize, fn(&mut Ui, &Situacao, &mut Itens<'_>))| {
                let botao = MenuButton::new(rotulo(ui, i, sublinhar));
                let (r, _) = botao.ui(ui, |ui| {
                    ui.set_min_width(220.0);
                    let mut itens = Itens {
                        pedido: &mut pedido,
                        focar: &mut focar,
                    };
                    // Em uma janela baixa, o menu rola.
                    let altura = ui.ctx().content_rect().height() - ALTURA - 24.0;
                    ScrollArea::vertical()
                        .max_height(altura)
                        .show(ui, |ui| conteudo(ui, &s, &mut itens));
                });
                r.id
            };
            conteudos.into_iter().enumerate().map(um).collect()
        });
        self.menu.botoes = botoes.inner;
        self.menu.focar_primeiro = focar && self.menu.aberto(ui.ctx()).is_some();
        if let Some(a) = pedido {
            self.fazer(ui.ctx(), a);
            ui.ctx().request_repaint();
        }
    }

    fn fazer(&mut self, ctx: &egui::Context, a: Acao) {
        let n = self.abas.len();
        let aba = &mut self.abas[self.ativa];
        match a {
            Acao::Abrir => self.escolher_arquivos(ctx),
            Acao::Recarregar => aba.recarregar(),
            Acao::Salvar => aba.salvar(),
            Acao::SalvarComo => aba.salvar_como(),
            Acao::PermitirEdicao => aba.alternar_edicao(),
            Acao::Desfazer => aba.mandar(Comando::Desfazer),
            Acao::Refazer => aba.mandar(Comando::Refazer),
            Acao::Recortar => aba.mandar(Comando::Recortar),
            Acao::Colar => aba.colar(ctx),
            Acao::Excluir => aba.mandar(Comando::Apagar(Passo::Caractere(Direcao::Depois))),
            Acao::ArquivosDoPacote => aba.leitura.pedir(Pedido::ListarPacote),
            Acao::Extrair => aba.extrair(),
            Acao::FecharAba => self.pedir_para_fechar(ctx, self.ativa),
            Acao::Sair => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Acao::Copiar => aba.copiar(),
            Acao::SelecionarTudo => aba.selecionar_tudo(),
            Acao::Buscar => aba.abrir_na_busca(),
            Acao::Proxima => aba.saltar(Pedido::Proxima),
            Acao::Anterior => aba.saltar(Pedido::Anterior),
            Acao::LimparBusca => aba.limpar_busca(),
            Acao::Filtrar => aba.abrir_no_filtro(),
            Acao::LimparFiltros => aba.limpar_filtros(),
            Acao::IrPara => aba.ir_para = Some(String::new()),
            Acao::Inicio => aba.navegar(Nav::Start),
            Acao::Fim => aba.navegar(Nav::End),
            Acao::AoVivo => aba.alternar_ao_vivo(),
            Acao::Numerar => aba.leitura.pedir(Pedido::ContinuarIndexacao),
            Acao::Codificacao(c) => aba.leitura.pedir(Pedido::Codificacao(c)),
            Acao::Tema(t) => self.painel.escolher_tema(ctx, t),
            Acao::ProximaAba => self.ativar(ctx, (self.ativa + 1) % n),
            Acao::AbaAnterior => self.ativar(ctx, (self.ativa + n - 1) % n),
            Acao::Favoritos => self.painel.alternar(),
            Acao::Favoritar => {
                if let Some(c) = aba.caminho.clone() {
                    self.painel.adicionar(&c, None);
                }
            }
            Acao::NovoFavorito => self.painel.pedir_favorito(ctx),
            Acao::VariosFavoritos => self.painel.pedir_varios(ctx),
            Acao::NovaCategoria => self.painel.pedir_categoria(ctx),
            Acao::VerificarFavoritos => self.painel.verificar_tudo(),
            Acao::Relatar => (self.sistema.abrir_link)(RELATOS),
            Acao::Sobre => self.menu.sobre = true,
        }
    }

    pub(super) fn dialogo_sobre(&mut self, ctx: &egui::Context) {
        if !self.menu.sobre {
            self.menu.icone = None;
            self.menu.sobre_onde = None;
            return;
        }
        if self.menu.icone.is_none() {
            let imagem = icone::imagem(SOBRE_ICONE * ctx.pixels_per_point());
            let carregar = |i| ctx.load_texture("sobre", i, TextureOptions::LINEAR);
            self.menu.icone = imagem.map(carregar);
        }
        let icone = self.menu.icone.as_ref();
        // Em uma janela pequena, o texto rola e os botões continuam na tela.
        let tela = ctx.content_rect().size();
        let largura = SOBRE_LARGURA.min(tela.x - 56.0);
        let altura = tela.y - 136.0;
        let mut fechar = ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Escape)
                || i.consume_key(Modifiers::NONE, Key::Enter)
        });
        let mut link = None;
        let mostrada = egui::Window::new("Sobre o RustNotes")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(14.0))
            .show(ctx, |ui| {
                ui.set_width(largura);
                ScrollArea::vertical()
                    .max_height(altura)
                    .show(ui, |ui| texto_do_sobre(ui, icone));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let estrela = ui.button("Deixar uma estrela").on_hover_text(REPOSITORIO);
                    if estrela.clicked() {
                        link = Some(REPOSITORIO);
                    }
                    if ui
                        .button("Relatar no GitHub")
                        .on_hover_text(RELATOS)
                        .clicked()
                    {
                        link = Some(RELATOS);
                    }
                    fechar |= ui.button("Fechar").clicked();
                });
            });
        // O texto que rola só é medido depois de desenhado, e a janela se acomoda no quadro
        // seguinte. O `egui` nem sempre o pede, e os botões ficariam de fora.
        let onde = mostrada.map(|m| m.response.rect);
        if self.menu.sobre_onde != onde {
            self.menu.sobre_onde = onde;
            ctx.request_repaint();
        }
        if let Some(l) = link {
            (self.sistema.abrir_link)(l);
        }
        if fechar {
            self.menu.sobre = false;
        }
    }
}

fn texto_do_sobre(ui: &mut Ui, icone: Option<&TextureHandle>) {
    ui.set_width(ui.available_width());
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        if let Some(i) = icone {
            ui.image((i.id(), vec2(SOBRE_ICONE, SOBRE_ICONE)));
            ui.add_space(6.0);
        }
        ui.vertical(|ui| {
            let nome = concat!("RustNotes ", env!("CARGO_PKG_VERSION"));
            ui.label(RichText::new(nome).size(20.0).strong());
            ui.weak("Leitor e editor de logs gigantes para Windows");
        });
    });
    ui.add_space(8.0);
    ui.label(
        "O RustNotes nasceu de uma dificuldade comum: abrir logs de vários gigabytes sem travar \
         o computador. Em vez de carregar o arquivo inteiro, ele lê do disco só o que está na \
         tela ou o que a busca precisa. Assim, a memória continua baixa mesmo em arquivos com \
         mais de 10\u{a0}GB.",
    );
    ui.add_space(8.0);
    ui.strong("O que você pode fazer");
    for item in O_QUE_FAZ {
        ui.horizontal_top(|ui| {
            ui.label("•");
            ui.add(egui::Label::new(item).wrap());
        });
    }
    ui.add_space(8.0);
    ui.label(
        "Encontrou um problema ou tem uma ideia de melhoria? Conte em um comentário na página de \
         Issues do projeto no GitHub.",
    );
    ui.weak("Software livre, sob a licença MIT");
    ui.add_space(8.0);
    ui.strong("Gostou do RustNotes? Deixe uma estrela no GitHub!");
    ui.label("Ela ajuda outras pessoas a encontrar o projeto.");
}
