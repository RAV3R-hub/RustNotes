//! O modo de edição na janela: teclado, cursor, mensagens do salvamento e a pergunta antes de
//! perder alterações.

use eframe::egui::text_selection::LabelSelectionState;
use eframe::egui::{Event, FocusDirection, Order, Ui, ViewportCommand};
use rustnotes_core::copia::{Faixa, Ponto};
use rustnotes_core::document::{Direcao, Passo};

use super::extrair::{Fechando, ParaAJanela};
use super::selecao::{Area, Selecao};
use super::*;
use crate::leitura::{Andada, Comando, Marcado, ResumoDaEdicao, Salvar};

/// Depois disto, o que for colado não é mais resposta ao menu.
const ESPERA_DE_COLAR: Duration = Duration::from_secs(1);

/// O que a janela sabe da edição sem esperar a leitura.
#[derive(Default)]
pub(super) struct NaTela {
    /// O último comando enviado, o último que muda o texto e o último do mouse.
    seq: u64,
    seq_que_muda: u64,
    /// O último pedido de salvar com outro nome.
    seq_que_salva: u64,
    seq_do_mouse: u64,
    marcado: Option<Marcado>,
    /// O último aviso de que o cursor precisa aparecer.
    rolou: u64,
    colando: Option<Instant>,
    dica: Option<Dica>,
}

/// Alguém digitou onde não dá.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dica {
    SoLeitura,
    ComFiltro,
}

/// O que estava para acontecer quando havia alterações não salvas.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Depois {
    FecharAba,
    SairDoPrograma,
    EncerrarEdicao,
    Recarregar,
}

/// A pergunta sobre as alterações de uma aba.
pub(super) struct SalvarAntes {
    aba: u64,
    depois: Depois,
    /// Já foi pedido: falta este comando terminar.
    salvando: Option<u64>,
}

/// O texto só recebe teclas se nada está na frente dele.
fn algo_na_frente(ctx: &egui::Context) -> bool {
    let camadas = ctx.memory(|m| m.areas().visible_layer_ids());
    camadas
        .iter()
        .any(|l| matches!(l.order, Order::Middle | Order::Foreground))
}

/// O que uma tecla faz no texto. `None` se ela não é da edição.
fn comando_da_tecla(k: Key, m: Modifiers) -> Option<Comando> {
    use Direcao::{Antes, Depois};
    if m.alt {
        return None;
    }
    let (ctrl, shift) = (m.ctrl || m.command, m.shift);
    let andar = |como| {
        Some(Comando::Andar {
            como,
            estende: shift,
        })
    };
    let por_palavra = |d| {
        if ctrl {
            Passo::Palavra(d)
        } else {
            Passo::Caractere(d)
        }
    };
    let ate_a_ponta = |d| {
        if ctrl {
            Passo::Texto(d)
        } else {
            Passo::Linha(d)
        }
    };
    match k {
        Key::ArrowLeft => andar(Andada::Passo(por_palavra(Antes))),
        Key::ArrowRight => andar(Andada::Passo(por_palavra(Depois))),
        Key::Home => andar(Andada::Passo(ate_a_ponta(Antes))),
        Key::End => andar(Andada::Passo(ate_a_ponta(Depois))),
        Key::ArrowUp if !ctrl => andar(Andada::Linhas(-1)),
        Key::ArrowDown if !ctrl => andar(Andada::Linhas(1)),
        Key::PageUp if !ctrl => andar(Andada::Paginas(-1)),
        Key::PageDown if !ctrl => andar(Andada::Paginas(1)),
        Key::Backspace => Some(Comando::Apagar(por_palavra(Antes))),
        Key::Delete if !shift => Some(Comando::Apagar(por_palavra(Depois))),
        Key::Enter if !ctrl => Some(Comando::Escrever("\n".into())),
        Key::Tab if !ctrl && !shift => Some(Comando::Escrever("\t".into())),
        Key::A if ctrl && !shift => Some(Comando::SelecionarTudo),
        Key::Z if ctrl && shift => Some(Comando::Refazer),
        Key::Z if ctrl => Some(Comando::Desfazer),
        Key::Y if ctrl && !shift => Some(Comando::Refazer),
        _ => None,
    }
}

/// Alguém tentou mudar o texto.
fn quer_escrever(e: &Event) -> bool {
    match e {
        Event::Text(t) => !t.trim().is_empty(),
        Event::Paste(_) | Event::Cut => true,
        Event::Key {
            key: Key::Backspace | Key::Delete,
            pressed: true,
            ..
        } => true,
        _ => false,
    }
}

impl Aba {
    pub(super) fn edicao(&self) -> Option<ResumoDaEdicao> {
        self.leitura.tela().edicao
    }

    /// Fechar agora perderia alterações, contando as que ainda estão a caminho da leitura.
    pub(super) fn modificado(&self) -> bool {
        self.edicao()
            .is_some_and(|e| e.modificado || e.seq < self.edicao.seq_que_muda)
    }

    /// Um salvamento está em andamento ou a caminho da leitura.
    pub(super) fn salvando(&self) -> bool {
        self.edicao()
            .is_some_and(|e| e.salvando || e.seq < self.edicao.seq_que_salva)
    }

    /// Fechar agora perderia alterações, ou uma cópia que ainda está sendo gravada.
    pub(super) fn falta_salvar(&self) -> bool {
        self.modificado() || self.salvando()
    }

    pub(super) fn mandar(&mut self, c: Comando) {
        let e = &mut self.edicao;
        e.seq += 1;
        if matches!(c, Comando::SalvarComo(_)) {
            e.seq_que_salva = e.seq;
        }
        if c.muda() {
            e.seq_que_muda = e.seq;
            e.dica = None;
        }
        self.leitura.pedir(Pedido::Editar(c, e.seq));
    }

    /// O cursor está na tela, e o teclado escreve.
    pub(super) fn escrevendo(&self, v: &Vista) -> bool {
        v.edicao.is_some() && v.filtro.is_none()
    }

    pub(super) fn escreve_agora(&self) -> bool {
        let vista = self.leitura.tela().vista;
        vista.is_some_and(|v| self.escrevendo(&v))
    }

    pub(super) fn alternar_edicao(&mut self) {
        if self.edicao().is_some() {
            if self.falta_salvar() {
                let antes = ParaAJanela::SalvarAntes(Depois::EncerrarEdicao);
                self.para_a_janela.push(antes);
            } else {
                self.leitura.pedir(Pedido::EncerrarEdicao);
            }
            return;
        }
        let marcado = self.selecao.as_ref().filter(|_| self.ha_selecao());
        let marcado = marcado.map(Selecao::marcado);
        self.edicao = NaTela::default();
        self.leitura.pedir(Pedido::PermitirEdicao(marcado));
    }

    pub(super) fn recarregar(&mut self) {
        if self.falta_salvar() {
            let antes = ParaAJanela::SalvarAntes(Depois::Recarregar);
            self.para_a_janela.push(antes);
        } else {
            self.leitura.pedir(Pedido::Recarregar);
        }
    }

    pub(super) fn salvar(&mut self) {
        if self.edicao().is_some() {
            self.mandar(Comando::Salvar);
        }
    }

    pub(super) fn salvar_como(&mut self) {
        if self.edicao().is_some() {
            self.para_a_janela.push(ParaAJanela::SalvarComo);
        }
    }

    /// O texto chega em um dos próximos quadros.
    pub(super) fn colar(&mut self, ctx: &egui::Context) {
        self.edicao.colando = Some(Instant::now());
        ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
        ctx.request_repaint();
    }

    pub(super) fn atalhos_da_edicao(&mut self, ctx: &egui::Context) {
        let consumir = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        // Com mais teclas primeiro: Ctrl+S também aceitaria Ctrl+Shift+S.
        if consumir(Modifiers::CTRL | Modifiers::SHIFT, Key::S) {
            self.salvar_como();
        } else if consumir(Modifiers::CTRL, Key::S) {
            self.salvar();
        }
        if consumir(Modifiers::CTRL, Key::E) {
            self.alternar_edicao();
        }
    }

    /// Vem antes de tudo o que usa o teclado: um texto digitado logo antes de `Ctrl+W` já conta
    /// como alteração, e `Tab` não pode mudar o foco.
    pub(super) fn teclas_da_edicao(&mut self, ctx: &egui::Context) {
        let Some(v) = self.leitura.tela().vista else {
            return;
        };
        let do_menu = self
            .edicao
            .colando
            .is_some_and(|t| t.elapsed() < ESPERA_DE_COLAR);
        if self.escrevendo(&v) && do_menu {
            let colado = ctx.input_mut(|i| {
                let p = i.events.iter().position(|e| matches!(e, Event::Paste(_)))?;
                match i.events.remove(p) {
                    Event::Paste(t) => Some(t),
                    _ => None,
                }
            });
            if let Some(t) = colado {
                self.edicao.colando = None;
                self.mandar(Comando::Colar(t));
            }
        }
        if ctx.egui_wants_keyboard_input() || self.ir_para.is_some() || algo_na_frente(ctx) {
            return;
        }
        if !self.escrevendo(&v) {
            if v.pacote.is_none() && ctx.input(|i| i.events.iter().any(quer_escrever)) {
                self.edicao.dica = Some(if v.edicao.is_some() {
                    Dica::ComFiltro
                } else {
                    Dica::SoLeitura
                });
            }
            return;
        }
        let de_um_rotulo = ctx.plugin::<LabelSelectionState>().lock().has_selection();
        let mut comandos = Vec::new();
        let mut esc = false;
        ctx.input_mut(|i| {
            let alt = i.modifiers.alt && !i.modifiers.ctrl;
            i.events.retain(|e| {
                let comando = match e {
                    Event::Text(t) if !alt => Some(Comando::Escrever(t.clone())),
                    Event::Paste(t) => Some(Comando::Colar(t.clone())),
                    Event::Copy if !de_um_rotulo => Some(Comando::Copiar),
                    Event::Cut => Some(Comando::Recortar),
                    Event::Key {
                        key: Key::Escape,
                        pressed: true,
                        ..
                    } => {
                        esc = true;
                        None
                    }
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => comando_da_tecla(*key, *modifiers),
                    _ => None,
                };
                let fica = comando.is_none();
                comandos.extend(comando);
                fica
            });
        });
        if esc {
            if v.copiando.is_some() {
                self.leitura.pedir(Pedido::CancelarCopia);
            } else if let Some(s) = self.selecao.as_ref().filter(|_| self.ha_selecao()) {
                let ponto = s.cursor();
                comandos.push(Comando::Selecionar(Marcado {
                    faixa: Faixa {
                        de: ponto,
                        ate: ponto,
                        linhas_inteiras: false,
                    },
                    ..s.marcado()
                }));
            }
        }
        if !comandos.is_empty() {
            // O egui já leu Tab e as setas, e moveria o foco.
            ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        }
        for c in comandos {
            self.mandar(c);
        }
    }

    /// A seleção da tela segue o cursor da leitura, menos enquanto o mouse a está mudando.
    pub(super) fn seguir_o_cursor(&mut self, ctx: &egui::Context, v: &Vista) {
        let Some(e) = v.edicao.filter(|_| self.escrevendo(v)) else {
            return;
        };
        let mouse = ctx.input(|i| i.pointer.primary_down() || i.pointer.primary_released());
        if !mouse && e.seq >= self.edicao.seq_do_mouse {
            self.selecao = Some(Selecao::entre(v, e.ancora, e.foco));
            self.edicao.marcado = None;
        }
    }

    /// Depois que o mouse mudou a seleção.
    pub(super) fn marcar_com_o_mouse(&mut self, v: &Vista) {
        let marcado = self.selecao.as_ref().map(Selecao::marcado);
        if self.escrevendo(v) && marcado.is_some() && marcado != self.edicao.marcado {
            self.edicao.marcado = marcado;
            if let Some(m) = marcado {
                self.mandar(Comando::Selecionar(m));
                self.edicao.seq_do_mouse = self.edicao.seq;
            }
        }
    }

    /// Rola na horizontal até o cursor, se foi o teclado que o moveu.
    pub(super) fn rolar_ate_o_cursor(&mut self, v: &Vista, largura: usize) {
        let Some(e) = v.edicao.filter(|e| e.rolar != self.edicao.rolou) else {
            return;
        };
        self.edicao.rolou = e.rolar;
        let Some(l) = v.linhas.iter().find(|l| l.offset == e.foco.linha) else {
            return;
        };
        let c = coluna_do_caractere(&l.text, e.foco.caractere);
        // O cursor no fim da linha também precisa de lugar.
        if c < self.coluna || c + 2 > self.coluna + largura {
            self.coluna = if c + 2 > largura {
                c.saturating_sub(largura * 3 / 4)
            } else {
                0
            };
        }
    }

    pub(super) fn desenhar_o_cursor(&self, ui: &Ui, v: &Vista, area: &Area, recortes: &Recortes) {
        let Some(s) = self.selecao.as_ref().filter(|_| self.escrevendo(v)) else {
            return;
        };
        let Ponto { linha, caractere } = s.cursor();
        if let Some(i) = v.linhas.iter().position(|l| l.offset == linha) {
            let textos = (v.linhas[i].text.as_str(), recortes.linhas[i].0.as_str());
            let y = area.corpo.top() + FOLGA + i as f32 * ALTURA_DA_LINHA;
            area.cursor(ui, y, textos, recortes.coluna, caractere);
        }
    }

    // Mensagens.

    pub(super) fn ha_mensagem_da_edicao(&self, tela: &Tela) -> bool {
        self.edicao.dica.is_some() || tela.salvar.as_deref().is_some_and(em_faixa)
    }

    /// O arquivo é outro.
    pub(super) fn esquecer_a_edicao(&mut self) {
        self.edicao.dica = None;
    }

    pub(super) fn mensagens_da_edicao(&mut self, ui: &mut Ui, tela: &Tela) {
        if let Some(d) = self.edicao.dica {
            faixa(ui, tema::FAIXA_DE_AVISO, |ui| {
                ui.colored_label(
                    Color32::WHITE,
                    match d {
                        Dica::SoLeitura => "Este arquivo está aberto só para leitura.",
                        Dica::ComFiltro => "Limpe os filtros para editar.",
                    },
                );
                if d == Dica::SoLeitura {
                    let permitir = ui.button("Permitir edição").on_hover_text("Ctrl+E");
                    if permitir.clicked() {
                        self.alternar_edicao();
                    }
                }
                if ui.button("Fechar").clicked() {
                    self.edicao.dica = None;
                }
            });
        }
        let Some(s) = tela.salvar.as_deref().filter(|s| em_faixa(s)) else {
            return;
        };
        let cor = match s {
            Salvar::Erro { .. } => tema::FAIXA_DE_ERRO,
            _ => tema::FAIXA_DE_AVISO,
        };
        faixa(ui, cor, |ui| {
            let (texto, confirmar, outro_nome) = match s {
                Salvar::Confirmar { texto, botao } => (texto, Some(*botao), false),
                Salvar::Erro { texto, outro_nome } => (texto, None, *outro_nome),
                Salvar::Pronto { texto, .. } => (texto, None, false),
                Salvar::Andando { .. } => return,
            };
            ui.colored_label(Color32::WHITE, texto);
            if outro_nome && ui.button("Salvar como…").clicked() {
                self.salvar_como();
            }
            if confirmar.is_some_and(|c| ui.button(c).clicked()) {
                self.leitura.pedir(Pedido::ConfirmarSalvar);
            }
            let fechar = if confirmar.is_some() {
                "Cancelar"
            } else {
                "Fechar"
            };
            if ui.button(fechar).clicked() {
                self.leitura.pedir(Pedido::CancelarSalvar);
            }
        });
    }

    /// No lugar do "Ao vivo", que não funciona durante a edição.
    pub(super) fn editando(&self, ui: &mut Ui, v: &Vista) {
        let c = tema::cores(ui);
        let (texto, cor) = if self.modificado() {
            ("● Alterações não salvas", c.pausado)
        } else {
            ("Editando", c.ativo)
        };
        ui.colored_label(cor, texto)
            .on_hover_text("Para voltar a só ler, use Editar → Permitir edição (Ctrl+E).");
        let novas = v.edicao.map_or(0, |e| e.novas_no_disco);
        if novas > 0 {
            let texto = format!("+{} no disco", tamanho_legivel(novas));
            ui.label(texto).on_hover_text(
                "Outro programa escreveu no fim deste arquivo. As linhas novas aparecem depois \
                 de salvar ou de encerrar a edição.",
            );
        }
    }

    /// Na barra de baixo.
    pub(super) fn andamento_do_salvar(&self, ui: &mut Ui) {
        match self.leitura.tela().salvar.as_deref() {
            Some(Salvar::Andando {
                nome,
                feito,
                terminando,
                conferindo,
            }) => {
                ui.separator();
                if *conferindo {
                    ui.label(format!("Conferindo na rede se chegou algo a {nome}…"))
                        .on_hover_text("Leva uns 15 segundos. O arquivo ainda não mudou.");
                } else {
                    ui.label(format!("Salvando {nome}: {feito}%"));
                }
                if !terminando && ui.small_button("Cancelar").clicked() {
                    self.leitura.pedir(Pedido::CancelarSalvar);
                }
            }
            Some(Salvar::Pronto {
                texto,
                atencao: false,
            }) => {
                ui.separator();
                ui.label(texto);
            }
            _ => {}
        }
    }
}

/// O que não cabe na barra de baixo.
fn em_faixa(s: &Salvar) -> bool {
    match s {
        Salvar::Andando { .. } => false,
        Salvar::Pronto { atencao, .. } => *atencao,
        Salvar::Confirmar { .. } | Salvar::Erro { .. } => true,
    }
}

fn faixa(ui: &mut Ui, cor: Color32, conteudo: impl FnOnce(&mut Ui)) {
    let moldura = egui::Frame::new().fill(cor).inner_margin(6);
    moldura.show(ui, |ui| ui.horizontal_wrapped(conteudo));
}

impl Janela {
    /// Pergunta antes de fazer algo que perderia as alterações da aba `i`.
    pub(super) fn salvar_antes(&mut self, ctx: &egui::Context, i: usize, depois: Depois) {
        self.ativar(ctx, i);
        // Quem quis fechar durante um salvamento já decidiu salvar.
        let salvando = self.abas[i].salvando();
        self.antes = Some(SalvarAntes {
            aba: self.abas[i].id,
            depois,
            salvando: salvando.then_some(self.abas[i].edicao.seq),
        });
        ctx.request_repaint();
    }

    pub(super) fn dialogo_de_salvar(&mut self, ctx: &egui::Context) {
        let Some(antes) = &self.antes else {
            return;
        };
        let depois = antes.depois;
        let Some(i) = self.abas.iter().position(|a| a.id == antes.aba) else {
            self.antes = None;
            return;
        };
        let aba = &mut self.abas[i];
        if !aba.falta_salvar() {
            let sem_copia = matches!(
                aba.leitura.tela().salvar.as_deref(),
                Some(Salvar::Erro { .. } | Salvar::Confirmar { .. })
            );
            if antes.salvando.is_some() && sem_copia {
                self.desistir_de_sair();
                self.ativar(ctx, i);
                return;
            }
            self.antes = None;
            self.seguir(ctx, i, depois);
            return;
        }
        let estado = aba.edicao().unwrap_or_default();
        if let Some(seq) = antes.salvando
            && estado.seq >= seq
            && !estado.salvando
        {
            // Não foi salvo, e a mensagem na aba explica por quê.
            self.desistir_de_sair();
            self.ativar(ctx, i);
            return;
        }
        let nome = aba.nome(&aba.leitura.tela());
        let salvando = antes.salvando.is_some();
        let teclas = ctx.input_mut(|i| {
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            (enter, i.consume_key(Modifiers::NONE, Key::Escape))
        });
        let (mut salvar, mut cancelar) = teclas;
        let mut perder = false;
        egui::Window::new("Salvar as alterações?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 80.0))
            .show(ctx, |ui| {
                if salvando {
                    ui.label(format!("Salvando {nome}…"));
                    cancelar |= ui.button("Cancelar").clicked();
                    return;
                }
                ui.label(format!("{nome} tem alterações que ainda não foram salvas."));
                ui.horizontal(|ui| {
                    salvar |= ui.button("Salvar").clicked();
                    perder = ui.button("Não salvar").clicked();
                    cancelar |= ui.button("Cancelar").clicked();
                });
            });
        if cancelar {
            if salvando {
                self.abas[i].leitura.pedir(Pedido::CancelarSalvar);
            }
            self.desistir_de_sair();
        } else if perder {
            self.antes = None;
            if depois == Depois::SairDoPrograma {
                self.descartadas.push(self.abas[i].id);
            }
            self.seguir(ctx, i, depois);
        } else if salvar && !salvando {
            self.abas[i].salvar();
            let seq = self.abas[i].edicao.seq;
            if let Some(a) = &mut self.antes {
                a.salvando = Some(seq);
            }
            ctx.request_repaint();
        }
    }

    /// O que alguém respondeu sobre outras abas não vale para a próxima vez.
    pub(super) fn desistir_de_sair(&mut self) {
        self.antes = None;
        self.descartadas.clear();
    }

    fn seguir(&mut self, ctx: &egui::Context, i: usize, depois: Depois) {
        match depois {
            Depois::FecharAba => self.fechar_sem_salvar(ctx, i),
            Depois::SairDoPrograma => self.continuar_saindo(ctx),
            Depois::EncerrarEdicao => self.abas[i].leitura.pedir(Pedido::EncerrarEdicao),
            Depois::Recarregar => self.abas[i].leitura.pedir(Pedido::Recarregar),
        }
        ctx.request_repaint();
    }

    fn por_salvar(&self) -> Option<usize> {
        let falta = |a: &Aba| a.falta_salvar() && !self.descartadas.contains(&a.id);
        self.abas.iter().position(falta)
    }

    /// Fechar o programa agora perderia algo.
    pub(super) fn perderia_algo(&self) -> bool {
        self.por_salvar().is_some() || self.abas.iter().any(Aba::gravando)
    }

    /// Uma pergunta por vez, até nada mais segurar o programa.
    pub(super) fn continuar_saindo(&mut self, ctx: &egui::Context) {
        if let Some(i) = self.por_salvar() {
            self.salvar_antes(ctx, i, Depois::SairDoPrograma);
        } else if self.abas.iter().any(Aba::gravando) {
            self.fechando = Some(Fechando::Programa);
        } else {
            self.pode_sair = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        ctx.request_repaint();
    }
}
