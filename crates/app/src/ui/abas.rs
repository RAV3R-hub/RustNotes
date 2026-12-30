//! A janela com suas abas: abrir vários arquivos, trocar, fechar e a faixa com os nomes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align2, Button, Event, FontId, Key, Modifiers, Rect, Sense, Stroke, Ui, vec2,
};
use rustnotes_core::preferencias::pasta_do_usuario;
use rustnotes_core::{diagnostico, fio};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;

use super::edicao::SalvarAntes;
use super::extrair::{Escolhido, Fechando, Sistema};
use super::favoritos::{Aberta, Painel, normal};
use super::menu::{self, Menu};
use super::{Aba, Medidor, Ritmo, tema};
use crate::extrair::Gravacao;
use crate::leitura::{AoVivo, Leitura, Salvar, Tela, Vista, milhar};

const ALTURA: f32 = 34.0;
const LARGURA_MAXIMA: f32 = 200.0;
const LARGURA_MINIMA: f32 = 110.0;
/// Espaço do `×`, que também é o dos sinais.
const LARGURA_DO_FECHAR: f32 = 24.0;
/// Espaço do `+` e, se nem todas couberem, da lista de abas.
const LARGURA_DO_MAIS: f32 = 40.0;
const LARGURA_DA_LISTA: f32 = 56.0;
/// `Ctrl+9` leva à última, como nos navegadores.
const NUMEROS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];
/// Acima disto, abrir de uma vez pode ter sido engano.
const SEM_PERGUNTAR: usize = 20;

pub struct Janela {
    /// Nunca fica vazia.
    pub(super) abas: Vec<Aba>,
    pub(super) ativa: usize,
    proximo_id: u64,
    nova_leitura: Box<dyn Fn() -> Leitura>,
    pub(super) escolhendo_arquivo: Arc<AtomicBool>,
    /// O que saiu do diálogo do Windows.
    escolhidos: Arc<Mutex<Vec<PathBuf>>>,
    /// Onde gravar o que as abas extraem.
    pub(super) destinos: Arc<Mutex<Vec<Escolhido>>>,
    pub(super) sistema: Sistema,
    /// Alguém quis fechar durante uma gravação, e a pergunta está na tela.
    pub(super) fechando: Option<Fechando>,
    /// Alguém quis fazer algo que perderia alterações, e a pergunta está na tela.
    pub(super) antes: Option<SalvarAntes>,
    /// Ao fechar o programa, as abas que podem perder as alterações.
    pub(super) descartadas: Vec<u64>,
    /// Já responderam que o programa pode fechar.
    pub(super) pode_sair: bool,
    /// Muitos arquivos, à espera de alguém confirmar.
    muitos: Option<Vec<PathBuf>>,
    /// A faixa precisa mostrar a aba ativa.
    rolar: bool,
    pub(super) titulo: String,
    pub(super) painel: Painel,
    pub(super) menu: Menu,
    medidor: Option<Medidor>,
    ritmo: Ritmo,
}

/// Compara só o texto do caminho: perguntar ao disco poderia travar a janela.
fn mesmo_arquivo(a: &Path, b: &Path) -> bool {
    normal(a) == normal(b)
}

/// Os nomes na faixa. A quem se repete, junta a pasta que difere, antes do nome, porque o fim do
/// texto é o que se corta.
fn com_pastas(nomes: Vec<String>, caminhos: &[Option<PathBuf>]) -> Vec<String> {
    let pastas = |i: usize| -> Vec<String> {
        let pasta = caminhos[i].as_ref().and_then(|c| c.parent());
        let partes = pasta.into_iter().flat_map(Path::iter);
        let partes: Vec<_> = partes.map(|p| p.to_string_lossy().into_owned()).collect();
        partes.into_iter().rev().collect()
    };
    let um = |i: usize, nome: &String| {
        let mesmo = nome.to_lowercase();
        let iguais = (0..nomes.len()).filter(|&j| j != i && nomes[j].to_lowercase() == mesmo);
        let outras: Vec<_> = iguais.map(pastas).collect();
        let minhas = pastas(i);
        if outras.is_empty() {
            return nome.clone();
        }
        // Quantas pastas são precisas para não haver outra igual.
        let unica = |n: &usize| outras.iter().all(|o| !o.starts_with(&minhas[..*n]));
        match (1..=minhas.len()).find(unica) {
            Some(1) => format!(r"{}\{nome}", minhas[0]),
            Some(n) => format!(r"{}\…\{nome}", minhas[n - 1]),
            None => nome.clone(),
        }
    };
    nomes.iter().enumerate().map(|(i, n)| um(i, n)).collect()
}

impl Janela {
    pub fn nova(ctx: &egui::Context, arquivos: Vec<PathBuf>, medidor: Option<Medidor>) -> Self {
        // SAFETY: só lê uma configuração do Windows.
        let duplo = f64::from(unsafe { GetDoubleClickTime() }) / 1000.0;
        ctx.options_mut(|o| o.input_options.max_double_click_delay = duplo);
        let avisar = ctx.clone();
        let nova_leitura = move || {
            let ctx = avisar.clone();
            Leitura::iniciar(move || ctx.request_repaint())
        };
        let mut janela = Self::com_leituras(
            Box::new(nova_leitura),
            medidor,
            Painel::novo(pasta_do_usuario(), ctx),
        );
        janela.abrir(ctx, arquivos);
        janela
    }

    pub(super) fn com_leituras(
        nova_leitura: Box<dyn Fn() -> Leitura>,
        medidor: Option<Medidor>,
        painel: Painel,
    ) -> Self {
        let mut janela = Self {
            abas: Vec::new(),
            ativa: 0,
            proximo_id: 0,
            nova_leitura,
            escolhendo_arquivo: Arc::default(),
            escolhidos: Arc::default(),
            destinos: Arc::default(),
            sistema: Sistema::do_windows(),
            fechando: None,
            antes: None,
            descartadas: Vec::new(),
            pode_sair: false,
            muitos: None,
            rolar: false,
            titulo: String::new(),
            painel,
            menu: Menu::default(),
            medidor,
            ritmo: Ritmo::novo(),
        };
        janela.criar();
        janela
    }

    /// Uma aba vazia, no fim.
    fn criar(&mut self) {
        self.proximo_id += 1;
        let aba = Aba::nova(self.proximo_id, (self.nova_leitura)());
        self.abas.push(aba);
    }

    pub(super) fn abrir(&mut self, ctx: &egui::Context, caminhos: Vec<PathBuf>) {
        if caminhos.len() > SEM_PERGUNTAR {
            self.muitos = Some(caminhos);
        } else {
            self.abrir_todos(ctx, caminhos);
        }
    }

    /// Um arquivo por aba; a do último fica ativa.
    fn abrir_todos(&mut self, ctx: &egui::Context, caminhos: Vec<PathBuf>) {
        let mut ultima = None;
        for caminho in caminhos {
            let ja = self.abas.iter().position(|a| {
                let dela = a.caminho.as_deref();
                dela.is_some_and(|c| mesmo_arquivo(c, &caminho))
            });
            let i = match ja {
                Some(i) => {
                    if self.abas[i].leitura.tela().nao_abriu().is_some() {
                        self.abas[i].abrir(caminho);
                    }
                    i
                }
                None => {
                    if !self.abas[self.ativa].livre() {
                        self.criar();
                        let nova = self.abas.len() - 1;
                        self.abas[nova].abrir(caminho);
                        nova
                    } else {
                        self.abas[self.ativa].abrir(caminho);
                        self.ativa
                    }
                }
            };
            ultima = Some(i);
        }
        if let Some(i) = ultima {
            self.ativar(ctx, i);
        }
    }

    pub(super) fn ativar(&mut self, ctx: &egui::Context, i: usize) {
        self.rolar = true;
        if i == self.ativa {
            return;
        }
        let antes = &mut self.abas[self.ativa];
        antes.sair();
        let lateral = antes.lateral;
        self.ativa = i;
        self.assumir(ctx, lateral);
    }

    /// A barra lateral é da janela; o teclado não pode continuar em um campo de outra aba.
    fn assumir(&mut self, ctx: &egui::Context, lateral: bool) {
        self.abas[self.ativa].lateral = lateral;
        ctx.memory_mut(|m| m.stop_text_input());
    }

    fn mover(&mut self, de: usize, para: usize) {
        let ativa = self.abas[self.ativa].id;
        let aba = self.abas.remove(de);
        self.abas.insert(para, aba);
        let onde = self.abas.iter().position(|a| a.id == ativa);
        self.ativa = onde.unwrap_or(para);
        self.rolar = true;
    }

    fn nomes(&self, telas: &[Tela]) -> Vec<String> {
        let nomes = self.abas.iter().zip(telas).map(|(a, t)| a.nome(t));
        let caminhos: Vec<_> = self.abas.iter().map(|a| a.caminho.clone()).collect();
        let mut nomes = com_pastas(nomes.collect(), &caminhos);
        for (nome, aba) in nomes.iter_mut().zip(&self.abas) {
            if aba.modificado() {
                nome.insert_str(0, "● ");
            }
        }
        nomes
    }

    /// Não pergunta nada. O que a aba fazia termina na thread dela, sem travar a janela.
    pub(super) fn fechar(&mut self, ctx: &egui::Context, i: usize) {
        let fechada = self.abas.remove(i);
        if self.abas.is_empty() {
            self.criar();
        }
        if i == self.ativa {
            self.ativa = i.min(self.abas.len() - 1);
            self.assumir(ctx, fechada.lateral);
        } else if i < self.ativa {
            self.ativa -= 1;
        }
        self.rolar = true;
    }

    /// O diálogo do Windows roda em outra thread, para a janela continuar respondendo.
    pub(super) fn escolher_arquivos(&self, ctx: &egui::Context) {
        if self.escolhendo_arquivo.swap(true, Ordering::Relaxed) {
            return;
        }
        let (saida, ocupado) = (self.escolhidos.clone(), self.escolhendo_arquivo.clone());
        let ctx = ctx.clone();
        fio::iniciar(move || {
            let escolhidos = rfd::FileDialog::new()
                .set_title("Abrir arquivos")
                .add_filter("Todos os arquivos", &["*"])
                .add_filter("Logs e textos", &["log", "txt", "csv", "json", "xml"])
                .add_filter("Compactados", &["gz", "zip", "tar", "tgz", "7z"])
                .pick_files();
            let mut saida = saida.lock().unwrap_or_else(PoisonError::into_inner);
            saida.extend(escolhidos.unwrap_or_default());
            ocupado.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    fn receber_arquivos(&mut self, ctx: &egui::Context) {
        let mut novos = {
            let mut e = self
                .escolhidos
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *e)
        };
        let soltos = ctx.input(|i| {
            let soltos = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf());
            soltos
                .filter(|c| !c.as_os_str().is_empty())
                .collect::<Vec<_>>()
        });
        if !self.painel.receber(ctx, &soltos) {
            novos.extend(soltos);
        }
        if !novos.is_empty() {
            self.abrir(ctx, novos);
        }
    }

    /// Vem antes dos campos de texto, que usariam as mesmas teclas.
    fn atalhos_das_abas(&mut self, ctx: &egui::Context) {
        let consumir = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        if consumir(Modifiers::CTRL, Key::O) {
            self.escolher_arquivos(ctx);
        }
        if consumir(Modifiers::CTRL, Key::B) {
            self.painel.alternar();
        }
        let n = self.abas.len();
        // Com mais teclas primeiro: Ctrl+Tab também aceitaria Ctrl+Shift+Tab.
        if consumir(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
            self.ativar(ctx, (self.ativa + n - 1) % n);
        } else if consumir(Modifiers::CTRL, Key::Tab) {
            self.ativar(ctx, (self.ativa + 1) % n);
        }
        for (i, tecla) in NUMEROS.into_iter().enumerate() {
            let i = if i == NUMEROS.len() - 1 { n - 1 } else { i };
            if consumir(Modifiers::CTRL, tecla) && i < n {
                self.ativar(ctx, i);
            }
        }
        // Segurar a tecla não pode fechar todas.
        let nova = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    Event::Key {
                        key: Key::W,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
        });
        if consumir(Modifiers::CTRL, Key::W) && nova {
            self.pedir_para_fechar(ctx, self.ativa);
        }
    }

    fn faixa_das_abas(&mut self, ui: &mut Ui, telas: &[Tela]) {
        ui.spacing_mut().item_spacing.x = 0.0;
        // A roda comum desloca a faixa, que só anda na horizontal.
        ui.style_mut().always_scroll_the_only_direction = true;
        let ctx = ui.ctx().clone();
        let nomes = self.nomes(telas);
        let mut pedido = None;
        ui.horizontal(|ui| {
            let n = telas.len() as f32;
            let mut espaco = ui.available_width() - LARGURA_DO_MAIS;
            let cabem = n * LARGURA_MINIMA <= espaco;
            if !cabem {
                espaco -= LARGURA_DA_LISTA;
            }
            let largura = (espaco / n).clamp(LARGURA_MINIMA, LARGURA_MAXIMA);
            let area = egui::ScrollArea::horizontal()
                .max_width(espaco)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            area.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let inicio = ui.max_rect().left();
                    for (i, tela) in telas.iter().enumerate() {
                        let nome = nomes[i].clone();
                        let dela = self.uma_aba(ui, i, tela, nome, largura, inicio);
                        pedido = dela.or(pedido.take());
                    }
                });
            });
            let mais = ui.add(Button::new("+").frame(false).min_size(vec2(36.0, ALTURA)));
            if mais.on_hover_text("Abrir em outra aba (Ctrl+O)").clicked() {
                self.escolher_arquivos(&ctx);
            }
            if !cabem {
                pedido = self.lista_das_abas(ui, telas, &nomes).or(pedido.take());
            }
        });
        self.rolar = false;
        match pedido {
            Some(Clique::Ativar(i)) => self.ativar(&ctx, i),
            Some(Clique::Fechar(i)) => self.pedir_para_fechar(&ctx, i),
            Some(Clique::Favoritar(i)) => {
                if let Some(c) = self.abas[i].caminho.clone() {
                    self.painel.adicionar(&c, None);
                }
            }
            Some(Clique::Mover(de, para)) => {
                self.ativar(&ctx, de);
                if de != para {
                    self.mover(de, para);
                }
            }
            None => {}
        }
    }

    fn lista_das_abas(&self, ui: &mut Ui, telas: &[Tela], nomes: &[String]) -> Option<Clique> {
        let mut pedido = None;
        let c = tema::cores(ui);
        ui.menu_button(format!("{} ▼", telas.len()), |ui| {
            egui::ScrollArea::vertical()
                .max_height(480.0)
                .show(ui, |ui| {
                    for (i, (tela, nome)) in telas.iter().zip(nomes).enumerate() {
                        let item = ui.horizontal(|ui| {
                            let item = ui.selectable_label(i == self.ativa, nome);
                            if i != self.ativa
                                && let Some((sinal, cor)) = sinal(tela, c)
                            {
                                ui.add_space(8.0);
                                ui.colored_label(cor, sinal);
                            }
                            item
                        });
                        if item.inner.clicked() {
                            pedido = Some(Clique::Ativar(i));
                            ui.close();
                        }
                    }
                });
        });
        pedido
    }

    /// `inicio` é onde a primeira aba começa, mesmo que esteja fora da faixa.
    fn uma_aba(
        &self,
        ui: &mut Ui,
        i: usize,
        tela: &Tela,
        nome: String,
        largura: f32,
        inicio: f32,
    ) -> Option<Clique> {
        let c = tema::cores(ui);
        let aba = &self.abas[i];
        let ativa = i == self.ativa;
        let (_, onde) = ui.allocate_space(vec2(largura, ALTURA));
        let id = egui::Id::unique(("aba", aba.id));
        let resposta = ui.interact(onde, id, Sense::click_and_drag());
        if ativa && self.rolar {
            ui.scroll_to_rect(onde, None);
        }
        let canto = Rect::from_min_max(
            egui::pos2(onde.right() - LARGURA_DO_FECHAR, onde.top()),
            onde.max,
        );
        let fechar = ui.interact(canto, id.with("fechar"), Sense::click());
        let em_cima = resposta.hovered() || fechar.hovered();

        let pintor = ui.painter().with_clip_rect(onde.intersect(ui.clip_rect()));
        if ativa || em_cima {
            let fundo = if ativa { c.barra } else { c.margem };
            pintor.rect_filled(onde, 0.0, fundo);
        }
        if ativa {
            let topo = Rect::from_min_size(onde.min, vec2(largura, 2.0));
            pintor.rect_filled(topo, 0.0, c.ativo);
        } else {
            let meio = onde.y_range().shrink(9.0);
            pintor.vline(onde.right() - 0.5, meio, Stroke::new(1.0, c.linha));
        }
        let fonte = FontId::proportional(13.0);
        let mut direita = canto.left();
        if ativa || em_cima {
            let cor = if fechar.hovered() { c.texto } else { c.fraca };
            pintor.text(
                canto.center(),
                Align2::CENTER_CENTER,
                "×",
                fonte.clone(),
                cor,
            );
        } else if let Some((sinal, cor)) = sinal(tela, c) {
            let lugar = egui::pos2(onde.right() - 8.0, onde.center().y);
            let sinal = pintor.text(lugar, Align2::RIGHT_CENTER, sinal, fonte.clone(), cor);
            direita = direita.min(sinal.left() - 6.0);
        } else {
            direita = onde.right() - 8.0;
        }
        let cor = if ativa { c.texto } else { c.fraca };
        let mut job = LayoutJob::simple_singleline(nome, fonte, cor);
        job.wrap.max_width = (direita - onde.left() - 12.0).max(0.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let texto = pintor.layout_job(job);
        let y = onde.center().y - texto.size().y / 2.0;
        pintor.galley(egui::pos2(onde.left() + 12.0, y), texto, cor);

        let arrasta = resposta.dragged_by(egui::PointerButton::Primary);
        if arrasta && let Some(p) = resposta.interact_pointer_pos() {
            let para = ((p.x - inicio) / largura).max(0.0) as usize;
            return Some(Clique::Mover(i, para.min(self.abas.len() - 1)));
        }
        let mut do_menu = None;
        resposta.context_menu(|ui| {
            let favoritar = Button::new("Adicionar aos favoritos…");
            if ui.add_enabled(aba.caminho.is_some(), favoritar).clicked() {
                do_menu = Some(Clique::Favoritar(i));
            }
            if ui.button("Fechar").clicked() {
                do_menu = Some(Clique::Fechar(i));
            }
        });
        if do_menu.is_some() {
            return do_menu;
        }
        let (clicou, do_meio) = (resposta.clicked(), resposta.middle_clicked());
        if let Some(caminho) = &aba.caminho {
            resposta.on_hover_text(caminho.display().to_string());
        }
        let fecha = fechar.on_hover_text("Fechar (Ctrl+W)");
        if fecha.clicked() || fecha.middle_clicked() || do_meio {
            Some(Clique::Fechar(i))
        } else {
            clicou.then_some(Clique::Ativar(i))
        }
    }

    fn dialogo_de_muitos(&mut self, ctx: &egui::Context) {
        let Some(caminhos) = &self.muitos else {
            return;
        };
        let (mut abrir, mut cancelar) = ctx.input_mut(|i| {
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            (enter, i.consume_key(Modifiers::NONE, Key::Escape))
        });
        egui::Window::new("Abrir muitos arquivos?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 80.0))
            .show(ctx, |ui| {
                ui.label(format!(
                    "São {} arquivos, e cada um vai abrir em uma aba.",
                    caminhos.len()
                ));
                ui.horizontal(|ui| {
                    abrir |= ui.button("Abrir todos").clicked();
                    cancelar |= ui.button("Cancelar").clicked();
                });
            });
        if cancelar {
            self.muitos = None;
        } else if abrir && let Some(caminhos) = self.muitos.take() {
            self.abrir_todos(ctx, caminhos);
        }
    }

    pub fn desenhar(&mut self, ui: &mut Ui, trabalho: Option<f32>) {
        let ctx = ui.ctx().clone();
        self.receber_arquivos(&ctx);
        self.receber_destinos();
        self.dialogo_de_muitos(&ctx);
        self.dialogo_de_salvar(&ctx);
        self.dialogo_de_fechar(&ctx);
        self.dialogo_sobre(&ctx);
        let com_menu = self.menu.teclas(&ctx);
        if !com_menu {
            self.abas[self.ativa].teclas_da_edicao(&ctx);
            self.atalhos_das_abas(&ctx);
        }
        self.painel.preparar(&ctx);
        self.painel.dialogos(&ctx);
        let favoritos = std::mem::take(&mut self.painel.abrir);
        if !favoritos.is_empty() {
            self.abrir(&ctx, favoritos);
        }
        let moldura = egui::Frame::new().fill(tema::cores(ui).barra);
        egui::Panel::top("menu")
            .exact_size(menu::ALTURA)
            .show_separator_line(false)
            .frame(moldura.inner_margin(egui::Margin::symmetric(4, 2)))
            .show(ui, |ui| {
                let tela = self.abas[self.ativa].leitura.tela();
                self.barra_do_menu(ui, &tela, com_menu);
            });
        let telas: Vec<Tela> = self.abas.iter().map(|a| a.leitura.tela()).collect();
        let com_arquivo = self.abas.iter().zip(&telas).filter_map(|(a, t)| {
            let ao_vivo = |v: &Arc<Vista>| v.ao_vivo != AoVivo::Desligado;
            Some(Aberta {
                aba: a.id,
                caminho: a.caminho.as_deref()?,
                ao_vivo: t.vista.as_ref().is_some_and(ao_vivo),
            })
        });
        let com_arquivo: Vec<_> = com_arquivo.collect();
        self.painel.acompanhar(&ctx, &com_arquivo);
        if self.abas.len() > 1 || !self.abas[0].livre() {
            let moldura = egui::Frame::new().fill(tema::cores(ui).abas);
            egui::Panel::top("abas")
                .exact_size(ALTURA)
                .show_separator_line(false)
                .frame(moldura)
                .show(ui, |ui| self.faixa_das_abas(ui, &telas));
        }
        for (i, aba) in self.abas.iter_mut().enumerate() {
            aba.ocultar(i != self.ativa);
        }

        let abertos: Vec<String> = if self.painel.aparece() {
            let caminhos = self.abas.iter().filter_map(|a| a.caminho.as_deref());
            caminhos.map(normal).collect()
        } else {
            Vec::new()
        };
        let aba = &mut self.abas[self.ativa];
        // De novo, porque a aba pode ter mudado neste quadro.
        let tela = aba.leitura.tela();
        aba.virada = self.painel.virada_de(aba.id).map(String::from);
        aba.com_menu = com_menu;
        aba.desenhar(ui, &tela, &mut self.painel, &abertos);
        if let Some(abrir) = aba.quer_virada.take() {
            self.painel.responder_a_virada(aba.id, abrir);
            ctx.request_repaint();
        }
        let fechar = std::mem::take(&mut aba.quer_fechar);
        let titulo = aba.titulo_da_janela(&tela);
        if titulo != self.titulo {
            self.titulo.clone_from(&titulo);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(titulo));
        }
        self.atender_a_aba(&ctx);
        if fechar {
            self.pedir_para_fechar(&ctx, self.ativa);
            ctx.request_repaint();
        }

        if diagnostico::ativo() {
            self.ritmo.quadro(trabalho);
        }
        if let Some(m) = &mut self.medidor {
            let com_linhas = tela.vista.is_some_and(|v| !v.linhas.is_empty());
            m.quadro(trabalho, com_linhas);
        }
    }
}

enum Clique {
    Ativar(usize),
    Fechar(usize),
    /// Adicionar aos favoritos.
    Favoritar(usize),
    /// De um lugar para outro, enquanto é arrastada.
    Mover(usize, usize),
}

/// O que aconteceu em uma aba que não aparece.
fn sinal(tela: &Tela, c: &tema::Cores) -> Option<(String, egui::Color32)> {
    let r = tela.resumo;
    match tela.salvar.as_deref() {
        Some(Salvar::Erro { .. }) => return Some(("!".into(), c.erro)),
        Some(Salvar::Confirmar { .. }) => return Some(("?".into(), c.filtro)),
        _ => {}
    }
    let gravacao = tela.gravacao.as_deref();
    let falhou = matches!(
        gravacao,
        Some(Gravacao::Erro(_) | Gravacao::Pronta { dano: Some(_), .. })
    );
    if r.atencao || tela.erro.is_some() || falhou {
        return Some(("!".into(), c.erro));
    }
    let sem_resposta = matches!(
        gravacao,
        Some(Gravacao::Confirmar { .. } | Gravacao::SemNome { .. })
    );
    if tela.pergunta.is_some() || sem_resposta {
        return Some(("?".into(), c.filtro));
    }
    if let Some(feito) = r.feito {
        return Some((format!("{feito}%"), c.fraca));
    }
    match r.linhas_novas {
        Some(0) => None,
        Some(n) => Some((format!("+{}", milhar(n)), c.ativo)),
        None => Some(("+".into(), c.ativo)),
    }
}

impl eframe::App for Janela {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.conferir_saida(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.desenhar(ui, frame.info().cpu_usage);
    }
}
