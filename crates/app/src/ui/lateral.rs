//! Barra lateral com a busca e o filtro, aberta com `Ctrl+F`.

use std::time::{Duration, Instant};

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{
    self, Align, Button, Id, Key, Layout, Modifiers, Panel, RichText, Stroke, TextEdit, vec2,
};
use rustnotes_core::consulta::Consulta;

use super::{Aba, Lido, aviso_do_periodo, contagem, tema};
use crate::filtros::{EmUso, NOMES_DOS_CAMPOS};
use crate::leitura::{Pedido, Vista};

pub(super) const LARGURA: f32 = 320.0;
const LARGURA_MINIMA: f32 = 260.0;
/// Espaço dos botões `Aa` e `.*`, ao lado do campo.
const LARGURA_DAS_OPCOES: f32 = 88.0;
/// Quanto o filtro espera depois da última tecla.
pub(super) const ESPERA_DO_FILTRO: Duration = Duration::from_millis(300);

const LARGURA_DO_ROTULO: f32 = 52.0;
const LARGURA_DO_LIMPAR: f32 = 28.0;

/// Uma parte da barra que começa fechada. O título diz se há um filtro em uso nela.
fn secao(
    ui: &mut egui::Ui,
    nome: &str,
    em_uso: &[EmUso],
    aba: u64,
    conteudo: impl FnOnce(&mut egui::Ui),
) {
    let titulo = if em_uso.is_empty() {
        RichText::new(nome)
    } else {
        let curtos: Vec<&str> = em_uso.iter().map(|f| f.curto.as_str()).collect();
        let texto = format!("{nome}: {}", curtos.join(" · "));
        RichText::new(texto).color(tema::cores(ui).filtro)
    };
    egui::CollapsingHeader::new(titulo)
        .id_salt((nome, aba))
        .show(ui, conteudo);
}

/// Campo de busca ou de filtro.
pub(super) struct Campo {
    id: Id,
    pub consulta: Consulta,
    /// A última alteração que ainda não foi enviada.
    pub mudou_em: Option<Instant>,
    pub focar: bool,
    pub tinha_foco: bool,
}

impl Campo {
    /// Cada aba tem os seus, para o egui não misturar o cursor e o desfazer.
    pub fn novo(id: &str, aba: u64) -> Self {
        Self {
            id: Id::unique((id, aba)),
            consulta: Consulta::default(),
            mudou_em: None,
            focar: false,
            tinha_foco: false,
        }
    }

    pub fn limpar(&mut self) {
        self.consulta.texto.clear();
        self.mudou_em = None;
    }

    /// O termo para enviar; vazio desliga a busca ou o filtro.
    fn termo(&mut self) -> Option<Consulta> {
        self.mudou_em = None;
        (!self.vazio()).then(|| self.consulta.clone())
    }

    fn vazio(&self) -> bool {
        self.consulta.texto.is_empty()
    }

    /// Devolve `true` se um botão de opção foi clicado.
    fn mostrar(&mut self, ui: &mut egui::Ui, erro: Option<&str>) -> bool {
        let clicou = ui.horizontal(|ui| {
            let largura = (ui.available_width() - LARGURA_DAS_OPCOES).max(60.0);
            let campo = TextEdit::singleline(&mut self.consulta.texto)
                .id(self.id)
                .margin(vec2(8.0, 5.0));
            let campo = ui.add(campo.desired_width(largura));
            if campo.changed() {
                self.mudou_em = Some(Instant::now());
            }
            if std::mem::take(&mut self.focar) {
                campo.request_focus();
                let fim = CCursor::new(self.consulta.texto.chars().count());
                let mut estado = TextEdit::load_state(ui.ctx(), self.id).unwrap_or_default();
                let tudo = CCursorRange::two(CCursor::new(0), fim);
                estado.cursor.set_char_range(Some(tudo));
                estado.store(ui.ctx(), self.id);
            }
            self.tinha_foco = campo.has_focus();
            ui.spacing_mut().item_spacing.x = 4.0;
            let maiusculas = ui
                .toggle_value(&mut self.consulta.diferenciar_maiusculas, "Aa")
                .on_hover_text("Diferenciar maiúsculas de minúsculas");
            let regex = ui
                .toggle_value(&mut self.consulta.regex, ".*")
                .on_hover_text("Expressão regular");
            maiusculas.clicked() || regex.clicked()
        });
        if let Some(e) = erro {
            ui.colored_label(tema::cores(ui).erro, e);
        }
        clicou.inner
    }
}

/// Um campo sem opções, com um `×` para esvaziar.
struct CampoSimples {
    id: Id,
    texto: String,
    mudou: bool,
    tinha_foco: bool,
}

impl CampoSimples {
    fn novo(id: &str, aba: u64) -> Self {
        Self {
            id: Id::unique((id, aba)),
            texto: String::new(),
            mudou: false,
            tinha_foco: false,
        }
    }

    fn mostrar(&mut self, ui: &mut egui::Ui, rotulo: &str, vazio: &str) {
        ui.horizontal(|ui| {
            let altura = ui.spacing().interact_size.y;
            ui.allocate_ui(vec2(LARGURA_DO_ROTULO, altura), |ui| {
                ui.set_min_width(LARGURA_DO_ROTULO);
                ui.label(rotulo);
            });
            let largura = (ui.available_width() - LARGURA_DO_LIMPAR).max(60.0);
            let campo = TextEdit::singleline(&mut self.texto)
                .id(self.id)
                .hint_text(vazio)
                .margin(vec2(8.0, 5.0));
            let campo = ui.add(campo.desired_width(largura));
            self.mudou |= campo.changed();
            // `has_focus` seria falso ao ir a outro programa, com a data ainda pela metade.
            self.tinha_foco = ui.memory(|m| m.has_focus(self.id));
            if !self.texto.is_empty() {
                let limpar = ui.add(Button::new("×").frame(false));
                if limpar.on_hover_text(format!("Limpar: {rotulo}")).clicked() {
                    self.texto.clear();
                    self.mudou = true;
                }
            }
        });
    }
}

/// Campos aplicados juntos, como estão sendo escritos.
pub(super) struct Grupo<const N: usize> {
    campos: [CampoSimples; N],
    /// A última versão aplicada que os campos mostraram.
    revisao: u64,
}

impl<const N: usize> Grupo<N> {
    pub fn novo(ids: [&str; N], aba: u64) -> Self {
        Self {
            campos: ids.map(|id| CampoSimples::novo(id, aba)),
            revisao: 0,
        }
    }

    pub fn recomecar(&mut self) {
        self.limpar();
        self.revisao = 0;
    }

    fn limpar(&mut self) {
        for c in &mut self.campos {
            c.texto.clear();
            c.mudou = false;
        }
    }

    /// Mostra o que acabou de ser aplicado, como uma data que foi completada.
    fn acompanhar(&mut self, revisao: u64, textos: &[String; N]) {
        // Com a parte fechada, os campos não são desenhados e nenhum está em uso.
        self.perder_foco();
        if revisao == self.revisao {
            return;
        }
        self.revisao = revisao;
        if !self.mudou() {
            for (c, t) in self.campos.iter_mut().zip(textos) {
                c.texto.clone_from(t);
            }
        }
    }

    fn mudou(&self) -> bool {
        self.campos.iter().any(|c| c.mudou)
    }

    fn tinha_foco(&self) -> bool {
        self.campos.iter().any(|c| c.tinha_foco)
    }

    fn vazios(&self) -> bool {
        self.campos.iter().all(|c| c.texto.trim().is_empty())
    }

    fn perder_foco(&mut self) {
        self.campos.iter_mut().for_each(|c| c.tinha_foco = false);
    }

    /// Os textos a aplicar.
    fn enviar(&mut self) -> [String; N] {
        self.campos.each_mut().map(|c| {
            c.mudou = false;
            c.texto.clone()
        })
    }

    /// Um valor pela metade seria um erro ou outra coisa: espera Enter ou a saída do campo.
    /// Pela rede, só o Enter serve.
    fn pronto(&self, rede: bool) -> bool {
        self.mudou() && (!rede && !self.tinha_foco() || self.vazios())
    }
}

impl Aba {
    pub(super) fn atalhos_da_busca(&mut self, ctx: &egui::Context) {
        let shift = Modifiers::SHIFT;
        let nada = Modifiers::NONE;
        // Com mais teclas primeiro: Ctrl+F também aceitaria Ctrl+Shift+F.
        let consumir = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        if consumir(Modifiers::CTRL | shift, Key::F) {
            self.abrir_no_filtro();
        } else if consumir(Modifiers::CTRL, Key::F) {
            if self.busca.tinha_foco {
                self.fechar_lateral(ctx);
            } else {
                self.abrir_na_busca();
            }
        }
        if consumir(Modifiers::CTRL, Key::L) {
            self.alternar_ao_vivo();
        }
        let na_busca = self.busca.tinha_foco;
        let no_filtro =
            self.filtro.tinha_foco || self.periodo.tinha_foco() || self.campos.tinha_foco();
        if consumir(shift, Key::F3) || na_busca && consumir(shift, Key::Enter) {
            self.ao_desenhar = Some(Pedido::Anterior);
        } else if consumir(nada, Key::F3) || na_busca && consumir(nada, Key::Enter) {
            self.ao_desenhar = Some(Pedido::Proxima);
        }
        if no_filtro && consumir(nada, Key::Enter) {
            self.ao_desenhar = Some(Pedido::Filtrar(None));
        }
        if (na_busca || no_filtro) && consumir(nada, Key::Escape) {
            self.fechar_lateral(ctx);
        }
    }

    pub(super) fn abrir_na_busca(&mut self) {
        self.lateral = true;
        self.busca.focar = true;
    }

    pub(super) fn abrir_no_filtro(&mut self) {
        self.lateral = true;
        self.filtro.focar = true;
    }

    /// Os termos continuam valendo; só o teclado volta ao texto.
    pub(super) fn fechar_lateral(&mut self, ctx: &egui::Context) {
        self.lateral = false;
        self.esquecer_o_foco();
        ctx.memory_mut(|m| m.stop_text_input());
    }

    /// A barra não está na tela: nenhum campo dela pode receber teclas.
    pub(super) fn esquecer_o_foco(&mut self) {
        for c in [&mut self.busca, &mut self.filtro] {
            c.focar = false;
            c.tinha_foco = false;
        }
        self.periodo.perder_foco();
        self.campos.perder_foco();
    }

    /// Ao trocar de aba, o filtro que esperava uma pausa na digitação vale já.
    pub(super) fn sair(&mut self) {
        let rede = self.leitura.tela().vista.is_some_and(|v| v.rede);
        for c in [&mut self.busca, &mut self.filtro] {
            c.focar = false;
            c.tinha_foco = false;
        }
        self.aplicar_pendentes(rede);
        self.ir_para = None;
    }

    /// Aplica já o que foi digitado. Pela rede, só o Enter faz isso.
    pub(super) fn aplicar_pendentes(&mut self, rede: bool) {
        if self.filtro.mudou_em.is_some() && (!rede || self.filtro.vazio()) {
            self.enviar_filtro();
        }
        self.periodo.perder_foco();
        self.campos.perder_foco();
        self.enviar_prontos(rede);
    }

    /// Há um filtro valendo, ou algo escrito nos campos dele.
    pub(super) fn ha_filtro(&self, v: Option<&Vista>) -> bool {
        let escrito = !(self.filtro.vazio() && self.periodo.vazios() && self.campos.vazios());
        v.is_some_and(|v| escrito || v.filtro.is_some())
    }

    pub(super) fn ha_busca(&self) -> bool {
        !self.busca.vazio()
    }

    pub(super) fn limpar_busca(&mut self) {
        self.busca.limpar();
        self.enviar_busca();
    }

    pub(super) fn limpar_filtros(&mut self) {
        self.filtro.limpar();
        self.periodo.limpar();
        self.campos.limpar();
        self.leitura.pedir(Pedido::LimparFiltros);
    }

    fn enviar_periodo(&mut self) {
        let [de, ate] = self.periodo.enviar();
        self.leitura.pedir(Pedido::Periodo(de, ate));
    }

    fn enviar_campos(&mut self) {
        let textos = self.campos.enviar();
        self.leitura.pedir(Pedido::Campos(textos));
    }

    fn enviar_prontos(&mut self, rede: bool) {
        if self.periodo.pronto(rede) {
            self.enviar_periodo();
        }
        if self.campos.pronto(rede) {
            self.enviar_campos();
        }
    }

    fn enviar_filtro(&mut self) {
        self.leitura.pedir(Pedido::Filtrar(self.filtro.termo()));
    }

    fn enviar_busca(&mut self) {
        self.leitura.pedir(Pedido::Buscar(self.busca.termo()));
    }

    /// Procura o que está escrito no campo, mesmo que ainda não tenha sido enviado.
    pub(super) fn saltar(&mut self, sentido: Pedido) {
        if self.busca.mudou_em.is_some() {
            self.enviar_busca();
        }
        if !self.busca.vazio() {
            self.leitura.pedir(sentido);
        }
    }

    pub(super) fn mostrar_lateral(&mut self, ui: &mut egui::Ui, v: &Vista) {
        if !self.lateral {
            return;
        }
        let metade = (ui.max_rect().width() / 2.0).max(LARGURA_MINIMA);
        let moldura = egui::Frame::new()
            .fill(tema::cores(ui).barra)
            .inner_margin(14);
        Panel::right("lateral")
            .default_size(LARGURA)
            .size_range(LARGURA_MINIMA..=metade)
            .resizable(true)
            .frame(moldura)
            .show(ui, |ui| {
                // Em uma janela baixa, tudo continua ao alcance.
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| self.conteudo_da_lateral(ui, v));
            });
    }

    fn conteudo_da_lateral(&mut self, ui: &mut egui::Ui, v: &Vista) {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Buscar").size(15.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let botao = ui.add(Button::new("×").frame(false));
                if botao.on_hover_text("Fechar esta barra (Esc)").clicked() {
                    self.fechar_lateral(ui.ctx());
                }
                ui.weak("Ctrl+F");
            });
        });
        if self.busca.mostrar(ui, v.erro_da_busca.as_deref()) {
            self.enviar_busca();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Anterior").on_hover_text("Shift+F3").clicked() {
                self.saltar(Pedido::Anterior);
            }
            if ui.button("Próxima").on_hover_text("F3").clicked() {
                self.saltar(Pedido::Proxima);
            }
            let limpar = ui.add_enabled(!self.busca.vazio(), Button::new("Limpar busca"));
            if limpar.clicked() {
                self.limpar_busca();
            }
        });
        if let Some(b) = &v.busca {
            ui.weak(contagem(b, "encontrada"));
        }
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Filtrar linhas").size(15.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.weak("Ctrl+Shift+F");
            });
        });
        if self.filtro.mostrar(ui, v.erro_do_filtro.as_deref()) {
            self.enviar_filtro();
        }
        self.secao_do_periodo(ui, v);
        self.secao_dos_campos(ui, v);
        let algum_mudou = self.periodo.mudou() || self.campos.mudou();
        if v.rede && (self.filtro.mudou_em.is_some() || algum_mudou) {
            ui.weak("Tecle Enter para filtrar.");
        }
        if let Some(f) = &v.filtro {
            ui.weak(contagem(f, "filtrada"));
            if let Some(aviso) = aviso_do_periodo(v) {
                ui.label(aviso);
                self.examinar_tudo(ui, f);
            }
        }
        let algum = self.ha_filtro(Some(v));
        ui.horizontal_wrapped(|ui| {
            let limpar = ui.add_enabled(algum, Button::new("Limpar filtros"));
            if limpar.clicked() {
                self.limpar_filtros();
            }
            self.botao_extrair(ui, v);
        });
        if v.filtro.is_some() {
            ui.weak("O filtro continua valendo com esta barra fechada.");
        }
        let leitura = v.filtro.as_ref().map(|f| f.leitura);
        let algum_termo = !(self.busca.vazio() && self.filtro.vazio() && self.campos.vazios());
        if v.rede && algum_termo && leitura != Some(Lido::SoOPeriodo) {
            ui.weak("Arquivo na rede: buscar e filtrar leem o arquivo inteiro e podem demorar.");
            if v.tem_datas && v.periodo.em_uso.is_none() {
                ui.weak("Escolha um período para ler menos.");
            }
        }
    }

    fn secao_do_periodo(&mut self, ui: &mut egui::Ui, v: &Vista) {
        self.periodo
            .acompanhar(v.periodo.revisao, &v.periodo.textos);
        secao(ui, "Período", v.periodo.em_uso.as_slice(), self.id, |ui| {
            if !v.tem_datas {
                ui.weak("Não reconheci data e hora neste arquivo.");
                return;
            }
            let [de, ate] = &mut self.periodo.campos;
            de.mostrar(ui, "De", "início do log");
            ate.mostrar(ui, "Até", "fim do log");
            if let Some(e) = &v.periodo.erro {
                ui.colored_label(tema::cores(ui).erro, e);
            }
            ui.menu_button("Atalhos ▼", |ui| {
                let vazio = Pedido::Periodo(String::new(), String::new());
                for (nome, pedido) in [
                    ("Últimos 15 minutos do log", Pedido::UltimosMinutos(15)),
                    ("Última hora do log", Pedido::UltimosMinutos(60)),
                    ("Limpar período", vazio),
                ] {
                    if ui.button(nome).clicked() {
                        self.leitura.pedir(pedido);
                        ui.close();
                    }
                }
            });
            ui.weak("Como 10:14, 1014 ou 02/01/2026 10:14:03. Só a hora vale para o dia na tela.");
        });
    }

    fn secao_dos_campos(&mut self, ui: &mut egui::Ui, v: &Vista) {
        self.campos.acompanhar(v.campos.revisao, &v.campos.textos);
        secao(ui, "Campos do log", &v.campos.em_uso, self.id, |ui| {
            if !v.tem_campos {
                ui.weak("Este log não tem as colunas do agente PASOE.");
                return;
            }
            for (c, nome) in self.campos.campos.iter_mut().zip(NOMES_DOS_CAMPOS) {
                let vazio = if nome == "Sessão" {
                    "qualquer uma"
                } else {
                    "qualquer um"
                };
                c.mostrar(ui, nome, vazio);
            }
            if let Some(e) = &v.campos.erro {
                ui.colored_label(tema::cores(ui).erro, e);
            }
            ui.weak("O valor precisa ser igual. Para mais de um, use vírgulas: AS-6, AS-7.");
        });
    }

    /// Envia o que foi digitado ou pedido, mesmo que a barra já esteja fechada.
    pub(super) fn enviar_pendentes(&mut self, ctx: &egui::Context, v: &Vista) {
        match self.ao_desenhar.take() {
            Some(Pedido::Filtrar(_)) => {
                self.enviar_filtro();
                if self.periodo.mudou() {
                    self.enviar_periodo();
                }
                if self.campos.mudou() {
                    self.enviar_campos();
                }
            }
            Some(salto) => self.saltar(salto),
            None => {}
        }
        // Apagar tudo desliga a busca na hora; um termo novo espera Enter ou F3.
        if self.busca.mudou_em.is_some() && self.busca.vazio() {
            self.enviar_busca();
        }
        self.enviar_prontos(v.rede);
        // Pela rede, um termo pela metade custaria caro: o filtro também espera Enter.
        if let Some(t) = self.filtro.mudou_em
            && (!v.rede || self.filtro.vazio())
        {
            match ESPERA_DO_FILTRO.checked_sub(t.elapsed()) {
                Some(falta) if !falta.is_zero() => ctx.request_repaint_after(falta),
                _ => self.enviar_filtro(),
            }
        }
    }

    /// Avisa que há linhas escondidas. O `×` desliga os filtros.
    pub(super) fn selo_do_filtro(&mut self, ui: &mut egui::Ui, filtros: &[EmUso], maximo: usize) {
        let cor = tema::cores(ui).filtro;
        let cortar = |f: &EmUso| {
            let mut curto: String = f.curto.chars().take(maximo).collect();
            if curto.len() < f.curto.len() {
                curto.push('…');
            }
            curto
        };
        let curtos: Vec<String> = filtros.iter().map(cortar).collect();
        let texto = match curtos.as_slice() {
            [um] => format!("Filtro: {um}"),
            // Em uma janela estreita, só cabe a quantidade.
            _ if maximo < 10 => format!("{} filtros", curtos.len()),
            _ => {
                let juntos = curtos.join(" · ");
                let cabe: String = juntos.chars().take(2 * maximo).collect();
                let resto = if cabe.len() < juntos.len() { "…" } else { "" };
                format!("{} filtros: {cabe}{resto}", curtos.len())
            }
        };
        let inteiros: Vec<&str> = filtros.iter().map(|f| f.inteiro.as_str()).collect();
        let dica = inteiros.join("\n");
        let moldura = egui::Frame::new()
            .stroke(Stroke::new(1.0, cor))
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(8, 2));
        moldura.show(ui, |ui| {
            ui.spacing_mut().button_padding = vec2(2.0, 1.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            // Da direita para a esquerda, como o resto deste lado da barra.
            let fechar = ui.add(Button::new("×").frame(false));
            if fechar.on_hover_text("Desligar os filtros").clicked() {
                self.limpar_filtros();
            }
            let texto = RichText::new(texto).color(cor);
            let selo = ui.add(Button::new(texto).frame(false));
            if selo.on_hover_text(dica).clicked() {
                self.abrir_no_filtro();
            }
        });
    }
}
