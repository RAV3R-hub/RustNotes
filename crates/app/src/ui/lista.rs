//! Lista dos arquivos de um pacote, para escolher qual abrir.

use std::sync::{Arc, PoisonError, RwLockReadGuard};

use eframe::egui::{
    self, Align, Align2, FontId, Key, Modifiers, Rect, ScrollArea, Sense, TextEdit, pos2, vec2,
};
use rustnotes_core::pacote::{AndamentoDaLista, Entrada, Impedimento, tamanho_legivel};

use super::LER_ATE_O_FIM;
use crate::leitura::{Lista, Pedido, milhar, porcento};

const ALTURA: f32 = 22.0;
const LARGURA_DA_DIREITA: f32 = 190.0;

/// O que está escrito e marcado na lista que está na tela.
pub(super) struct Escolha {
    lista: Arc<Lista>,
    filtro: String,
    /// Entradas que aparecem, na ordem do pacote.
    achadas: Vec<usize>,
    /// Quantas entradas já passaram pelo filtro.
    vistas: usize,
    marcada: usize,
    /// A marcada mudou pelo teclado e pode estar fora da tela.
    rolar: bool,
}

impl Escolha {
    pub fn nova(lista: Arc<Lista>) -> Self {
        let mut e = Self {
            lista,
            filtro: String::new(),
            achadas: Vec::new(),
            vistas: 0,
            marcada: 0,
            rolar: false,
        };
        e.filtrar_novas();
        e
    }

    pub fn serve(&self, lista: &Arc<Lista>) -> bool {
        Arc::ptr_eq(&self.lista, lista)
    }

    fn entradas(&self) -> RwLockReadGuard<'_, Vec<Entrada>> {
        let entradas = self.lista.entradas.read();
        entradas.unwrap_or_else(PoisonError::into_inner)
    }

    fn refiltrar(&mut self) {
        self.achadas.clear();
        self.vistas = 0;
        self.marcada = 0;
        self.rolar = true;
        self.filtrar_novas();
    }

    /// As que chegaram depois entram no fim, e a marcada continua a mesma.
    fn filtrar_novas(&mut self) {
        let termo = self.filtro.to_lowercase();
        let aparece = |e: &Entrada| {
            e.impedimento != Some(Impedimento::Pasta) && e.nome.to_lowercase().contains(&termo)
        };
        let entradas = self.entradas();
        let novas = entradas.iter().enumerate().skip(self.vistas);
        let novas: Vec<usize> = novas.filter(|(_, e)| aparece(e)).map(|(i, _)| i).collect();
        let vistas = entradas.len();
        drop(entradas);
        self.achadas.extend(novas);
        self.vistas = vistas;
    }

    fn teclado(&mut self, ctx: &egui::Context) -> Option<Pedido> {
        // Antes de desenhar o campo, que também usaria estas teclas.
        let (passo, enter, esc) = ctx.input_mut(|i| {
            let mut vezes = |k| i.count_and_consume_key(Modifiers::NONE, k) as isize;
            let linhas = vezes(Key::ArrowDown) - vezes(Key::ArrowUp);
            let paginas = vezes(Key::PageDown) - vezes(Key::PageUp);
            let passo = linhas + paginas * 20;
            (passo, vezes(Key::Enter) > 0, vezes(Key::Escape) > 0)
        });
        if passo != 0 {
            let ultima = self.achadas.len().saturating_sub(1);
            self.marcada = self.marcada.saturating_add_signed(passo).min(ultima);
            self.rolar = true;
        }
        if esc {
            return Some(Pedido::FecharLista);
        }
        let escolhida = self.achadas.get(self.marcada).filter(|_| enter);
        escolhida.map(|i| Pedido::EscolherEntrada(*i))
    }

    /// Devolve o que foi escolhido.
    pub fn mostrar(&mut self, ui: &mut egui::Ui, andamento: &AndamentoDaLista) -> Option<Pedido> {
        self.filtrar_novas();
        let mut pedido = self.teclado(ui.ctx());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let nome = self.lista.caminho.file_name().unwrap_or_default();
            ui.strong(format!("Escolha um arquivo de {}", nome.to_string_lossy()));
            if ui.button("Fechar lista").on_hover_text("Esc").clicked() {
                pedido = Some(Pedido::FecharLista);
            }
        });
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label("Nome:");
            let campo = ui.add(TextEdit::singleline(&mut self.filtro).desired_width(300.0));
            if campo.changed() {
                self.refiltrar();
            }
            campo.request_focus();
            let n = self.achadas.len();
            let s = if n == 1 { "" } else { "s" };
            let ate_agora = if andamento.completa {
                ""
            } else {
                " até agora"
            };
            ui.weak(format!("{} arquivo{s}{ate_agora}", milhar(n as u64)));
        });
        if let Some(p) = self.situacao(ui, andamento) {
            pedido = Some(p);
        }
        ui.add_space(4.0);
        let espaco = ui.spacing().item_spacing.y;
        let mut area = ScrollArea::vertical().auto_shrink(false);
        if std::mem::take(&mut self.rolar) {
            // Centraliza a marcada; a área corrige se passar do começo ou do fim.
            let meio = ui.available_height() / 2.0;
            let y = self.marcada as f32 * (ALTURA + espaco) - meio;
            area = area.vertical_scroll_offset(y.max(0.0));
        }
        area.show_rows(ui, ALTURA, self.achadas.len(), |ui, visiveis| {
            // Só as visíveis são copiadas: quem lê o pacote não espera o desenho.
            let entradas: Vec<Entrada> = {
                let todas = self.entradas();
                let visiveis = self.achadas[visiveis.clone()].iter();
                visiveis.map(|i| todas[*i].clone()).collect()
            };
            for (n, e) in visiveis.zip(&entradas) {
                let i = self.achadas[n];
                if linha(ui, e, n == self.marcada) {
                    self.marcada = n;
                    pedido = Some(Pedido::EscolherEntrada(i));
                }
            }
        });
        pedido
    }

    /// Enquanto a lista não está completa, ou se há algo errado com o pacote.
    fn situacao(&self, ui: &mut egui::Ui, a: &AndamentoDaLista) -> Option<Pedido> {
        let feito = porcento(a.progresso);
        let mais = "Pode haver mais arquivos.";
        let (texto, botao, pedido) = match &a.erro {
            _ if a.completa => {
                if let Some(d) = &a.dano {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.colored_label(ui.visuals().error_fg_color, format!("Atenção: {d}."));
                    });
                }
                return None;
            }
            Some(e) => (
                format!("Leitura do pacote interrompida em {feito}%: {e}. {mais}"),
                "Continuar",
                Pedido::ContinuarLista,
            ),
            None if a.andando => (
                format!("Procurando arquivos no pacote: {feito}%"),
                "Parar",
                Pedido::PararLista,
            ),
            None if self.lista.rede => (
                format!("Pacote na rede, lido até {feito}%. {mais}"),
                LER_ATE_O_FIM,
                Pedido::ContinuarLista,
            ),
            None => (
                format!("Leitura do pacote parada em {feito}%. {mais}"),
                "Continuar",
                Pedido::ContinuarLista,
            ),
        };
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(texto);
            ui.small_button(botao).clicked().then_some(pedido)
        })
        .inner
    }
}

/// Devolve `true` se a linha foi clicada.
fn linha(ui: &mut egui::Ui, e: &Entrada, marcada: bool) -> bool {
    let tamanho = vec2(ui.available_width(), ALTURA);
    let (onde, resposta) = ui.allocate_exact_size(tamanho, Sense::click());
    let visual = ui.visuals();
    if marcada {
        let cor = visual.selection.bg_fill.gamma_multiply(0.5);
        ui.painter().rect_filled(onde, 0.0, cor);
    } else if resposta.hovered() {
        ui.painter().rect_filled(onde, 0.0, visual.faint_bg_color);
    }
    let fraca = visual.weak_text_color();
    let cor = match e.impedimento {
        Some(_) => fraca,
        None => visual.text_color(),
    };
    let divisa = (onde.right() - LARGURA_DA_DIREITA).max(onde.left());
    let fonte = FontId::proportional(14.0);
    let esquerda = Rect::from_min_max(onde.min, pos2(divisa, onde.bottom()));
    let pintor = ui
        .painter()
        .with_clip_rect(esquerda.intersect(ui.clip_rect()));
    let inicio = pos2(onde.left() + 12.0, onde.center().y);
    let nome = pintor.text(inicio, Align2::LEFT_CENTER, &e.nome, fonte.clone(), cor);
    let direita = match (e.impedimento, e.tamanho) {
        (Some(i), _) => i.motivo().into(),
        (None, Some(t)) => tamanho_legivel(t),
        (None, None) => String::new(),
    };
    let fim = pos2(onde.right() - 16.0, onde.center().y);
    let alinhado = Align2([Align::Max, Align::Center]);
    ui.painter().text(fim, alinhado, direita, fonte, fraca);
    if nome.right() > divisa {
        resposta.on_hover_text(&e.nome).clicked()
    } else {
        resposta.clicked()
    }
}
