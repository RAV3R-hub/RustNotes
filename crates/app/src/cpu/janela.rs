//! O que o `eframe` faz com a janela, para o desenho sem placa de vídeo.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::UserEvent;
use eframe::egui::{self, Color32, ViewportBuilder, ViewportCommand, ViewportId, ViewportInfo};
use egui_winit::{ActionRequested, accesskit_winit};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::{Window, WindowId};

use super::pintor::Pintor;
use super::tela;
use crate::icone;
use crate::ui::Janela;

/// O menor tempo entre dois quadros. Pela rede, cada quadro custa mais.
const INTERVALO: Duration = Duration::from_millis(16);
const INTERVALO_REMOTO: Duration = Duration::from_millis(33);
/// Minimizada, só confere se há algo a fazer.
const INTERVALO_ESCONDIDA: Duration = Duration::from_millis(100);
/// Nenhuma textura vai para uma placa: o limite só evita um atlas de letras sem fim.
const MAIOR_TEXTURA: usize = 8192;

pub type Criar = Box<dyn FnOnce(&egui::Context) -> Janela>;

/// Só volta quando a janela for fechada.
pub fn abrir(
    eventos: &mut EventLoop<UserEvent>,
    moldura: ViewportBuilder,
    criar: Criar,
) -> Result<(), String> {
    let mut app = Aplicacao {
        avisos: eventos.create_proxy(),
        inicio: Some((moldura, criar)),
        aberta: None,
        erro: None,
    };
    let fim = eventos.run_app_on_demand(&mut app);
    match app.erro {
        Some(e) => Err(e),
        None => fim.map_err(|e| e.to_string()),
    }
}

struct Aplicacao {
    avisos: EventLoopProxy<UserEvent>,
    inicio: Option<(ViewportBuilder, Criar)>,
    aberta: Option<Aberta>,
    erro: Option<String>,
}

struct Aberta {
    // Antes da janela do Windows: os programas de acessibilidade ainda a usam ao soltar.
    estado: egui_winit::State,
    janela: Janela,
    ctx: egui::Context,
    info: ViewportInfo,
    pintor: Pintor,
    /// Quando desenhar de novo.
    proximo: Option<Instant>,
    ultimo: Option<Instant>,
    /// Se o próximo pedido de desenho é nosso, e não do Windows.
    pedido: bool,
    intervalo: Duration,
    /// Quanto o último quadro levou, em segundos.
    trabalho: Option<f32>,
    mostrada: bool,
    fechar: bool,
    window: Arc<Window>,
}

impl Aberta {
    fn nova(
        eventos: &ActiveEventLoop,
        avisos: &EventLoopProxy<UserEvent>,
        moldura: ViewportBuilder,
        criar: Criar,
    ) -> Result<Self, String> {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        ctx.options_mut(|o| o.max_passes = 2.try_into().expect("2 não é zero"));
        ctx.add_font_provider(Arc::new(
            egui_system_font_provider::SystemFontProvider::new(),
        ));
        // Escondida até o primeiro quadro, para não piscar vazia.
        let moldura = moldura.with_visible(false);
        let window = egui_winit::create_window(&ctx, eventos, &moldura)
            .map_err(|e| format!("o Windows não criou a janela: {e}"))?;
        icone::por(&window);
        tela::vigiar_perdas(&window);
        let window = Arc::new(window);
        let mut estado = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            eventos,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(MAIOR_TEXTURA),
        );
        estado.init_accesskit(eventos, &window, avisos.clone());
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &ctx, &window, true);
        let repintar = egui::mutex::Mutex::new(avisos.clone());
        ctx.set_request_repaint_callback(move |i| {
            let aviso = UserEvent::RequestRepaint {
                viewport_id: i.viewport_id,
                when: Instant::now() + i.delay,
                cumulative_pass_nr: i.current_cumulative_pass_nr,
            };
            // Só falha com o programa já fechando.
            let _ = repintar.lock().send_event(aviso);
        });
        let janela = criar(&ctx);
        // Cada quadro a menos é CPU e rede a menos em um servidor compartilhado.
        ctx.all_styles_mut(|s| {
            s.animation_time = 0.0;
            s.visuals.text_cursor.blink = false;
        });
        Ok(Self {
            estado,
            janela,
            ctx,
            info,
            pintor: Pintor::default(),
            proximo: Some(Instant::now()),
            ultimo: None,
            pedido: false,
            intervalo: if tela::sessao_remota() {
                INTERVALO_REMOTO
            } else {
                INTERVALO
            },
            trabalho: None,
            mostrada: false,
            fechar: false,
            window,
        })
    }

    fn agendar(&mut self, quando: Instant) {
        self.proximo = Some(self.proximo.map_or(quando, |p| p.min(quando)));
    }

    fn escondida(&self) -> bool {
        self.window.is_minimized() == Some(true)
    }

    /// Pede o quadro que já venceu, ou diz quando acordar.
    fn conferir(&mut self, eventos: &ActiveEventLoop) {
        let escondida = self.escondida();
        let intervalo = if escondida {
            INTERVALO_ESCONDIDA
        } else {
            self.intervalo
        };
        let livre = self.ultimo.map(|u| u + intervalo);
        let quando = self.proximo.map(|p| livre.map_or(p, |livre| livre.max(p)));
        match quando {
            Some(q) if q > Instant::now() => {
                eventos.set_control_flow(ControlFlow::WaitUntil(q));
                return;
            }
            // O Windows não pede para desenhar uma janela que ninguém vê.
            Some(_) if escondida || !self.mostrada => self.quadro(eventos, true),
            Some(_) => {
                self.proximo = None;
                self.pedido = true;
                self.window.request_redraw();
            }
            None => {}
        }
        let volta = self.proximo.map(|p| p.max(Instant::now() + intervalo));
        eventos.set_control_flow(volta.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    /// `tudo`: o Windows pode ter perdido o que estava na tela.
    fn quadro(&mut self, eventos: &ActiveEventLoop, tudo: bool) {
        let inicio = Instant::now();
        self.proximo = None;
        self.ultimo = Some(inicio);
        egui_winit::update_viewport_info(&mut self.info, &self.ctx, &self.window, false);
        let mut entrada = self.estado.take_egui_input(&self.window);
        entrada.viewports = std::iter::once((ViewportId::ROOT, self.info.clone())).collect();
        let fechando = self.info.close_requested();
        self.info.events.clear();

        if self.escondida() {
            let janela = &mut self.janela;
            let saida = self
                .ctx
                .run_logic(&entrada, |ctx| janela.conferir_saida(ctx));
            // O que chegou fica para quando a janela voltar.
            entrada.viewports.clear();
            entrada.append(std::mem::take(self.estado.egui_input_mut()));
            *self.estado.egui_input_mut() = entrada;
            self.estado.handle_platform_output_with_event_loop(
                &self.window,
                eventos,
                saida.platform_output,
            );
            let mut comandos = saida.viewport_commands;
            let comandos = comandos.remove(&ViewportId::ROOT).unwrap_or_default();
            self.obedecer(fechando, comandos);
            return;
        }

        let (janela, trabalho) = (&mut self.janela, self.trabalho);
        let mut saida = self.ctx.run_ui(entrada, |ui| {
            janela.conferir_saida(ui.ctx());
            janela.desenhar(ui, trabalho);
        });
        self.estado.handle_platform_output_with_event_loop(
            &self.window,
            eventos,
            std::mem::take(&mut saida.platform_output),
        );
        for (id, deltas) in &saida.textures_delta.set {
            for d in deltas {
                self.pintor.receber(*id, d);
            }
        }
        let formas = self
            .ctx
            .tessellate(std::mem::take(&mut saida.shapes), saida.pixels_per_point);
        let tamanho = self.window.inner_size();
        let tamanho = [tamanho.width as usize, tamanho.height as usize];
        let fundo = self.ctx.global_style().visuals.panel_fill;
        self.pintor
            .pintar(tamanho, saida.pixels_per_point, opaca(fundo), &formas);
        for id in &saida.textures_delta.free {
            self.pintor.liberar(*id);
        }
        saida.textures_delta.clear();

        let raiz = saida.viewport_output.get_mut(&ViewportId::ROOT);
        let comandos = raiz.map(|v| std::mem::take(&mut v.commands));
        let mut comandos = comandos.unwrap_or_default();
        let primeira = !std::mem::replace(&mut self.mostrada, true);
        if primeira {
            // O tema vem antes: com a janela visível, a barra de título não acompanharia.
            self.obedecer(fechando, std::mem::take(&mut comandos));
            self.window.set_visible(true);
        }
        let tudo = tela::perdeu() || tudo || primeira;
        let areas = self.pintor.mudou(tudo);
        if let Err(e) = tela::mostrar(&self.window, self.pintor.pontos(), tamanho[0], &areas) {
            log::warn!("quadro perdido: {e}");
            // Os resumos já contam com este quadro.
            self.pintor.esquecer();
        }
        self.trabalho = Some(inicio.elapsed().as_secs_f32());
        if !primeira {
            self.obedecer(fechando, comandos);
        }
    }

    fn obedecer(&mut self, fechando: bool, comandos: Vec<ViewportCommand>) {
        let desistiu = comandos.contains(&ViewportCommand::CancelClose);
        self.fechar |= fechando && !desistiu;
        let mudou_o_tema = comandos
            .iter()
            .any(|c| matches!(c, ViewportCommand::SetTheme(_)));
        let mut acoes = Vec::new();
        egui_winit::process_viewport_commands(
            &self.ctx,
            &mut self.info,
            comandos,
            &self.window,
            &mut acoes,
        );
        if mudou_o_tema && self.mostrada {
            tela::refazer_moldura(&self.window);
            self.pintor.esquecer();
            self.agendar(Instant::now());
        }
        let colar = acoes.iter().any(|a| matches!(a, ActionRequested::Paste));
        let mut colado = if colar {
            self.estado.clipboard_text().filter(|t| !t.is_empty())
        } else {
            None
        };
        let entrada = &mut self.estado.egui_input_mut().events;
        let antes = entrada.len();
        entrada.extend(acoes.into_iter().filter_map(|a| match a {
            ActionRequested::Copy => Some(egui::Event::Copy),
            ActionRequested::Cut => Some(egui::Event::Cut),
            ActionRequested::Paste => {
                let texto = colado.take()?;
                Some(egui::Event::Paste(texto.replace("\r\n", "\n")))
            }
            _ => None,
        }));
        if entrada.len() > antes || !self.info.events.is_empty() {
            self.agendar(Instant::now());
        }
    }
}

fn opaca(c: Color32) -> Color32 {
    Color32::from_rgb(c.r(), c.g(), c.b())
}

impl ApplicationHandler<UserEvent> for Aplicacao {
    fn resumed(&mut self, eventos: &ActiveEventLoop) {
        let Some((moldura, criar)) = self.inicio.take() else {
            return;
        };
        match Aberta::nova(eventos, &self.avisos, moldura, criar) {
            Ok(a) => self.aberta = Some(a),
            Err(e) => {
                self.erro = Some(e);
                eventos.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, evento: UserEvent) {
        let Some(a) = &mut self.aberta else {
            return;
        };
        match evento {
            UserEvent::RequestRepaint {
                when,
                cumulative_pass_nr,
                viewport_id,
            } => {
                // Um pedido antigo já foi atendido por um quadro mais novo.
                let atual = a.ctx.cumulative_pass_nr_for(viewport_id);
                if atual <= cumulative_pass_nr + 1 {
                    a.agendar(when);
                }
            }
            UserEvent::AccessKitActionRequest(e) => {
                match e.window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => {
                        a.ctx.enable_accesskit();
                    }
                    accesskit_winit::WindowEvent::ActionRequested(r) => {
                        a.estado.on_accesskit_action_request(r);
                    }
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                        a.ctx.disable_accesskit();
                    }
                }
                a.agendar(Instant::now());
            }
        }
    }

    fn window_event(&mut self, eventos: &ActiveEventLoop, id: WindowId, evento: WindowEvent) {
        // Os últimos eventos da janela que o OpenGL não conseguiu usar ainda chegam aqui.
        let Some(a) = self.aberta.as_mut().filter(|a| a.window.id() == id) else {
            return;
        };
        match evento {
            WindowEvent::RedrawRequested => {
                let nosso = std::mem::take(&mut a.pedido);
                a.quadro(eventos, !nosso);
            }
            WindowEvent::CloseRequested => {
                a.info.events.push(egui::ViewportEvent::Close);
                a.agendar(Instant::now());
            }
            WindowEvent::Destroyed => a.fechar = true,
            _ => {
                let resposta = a.estado.on_window_event(&a.window, &evento);
                match evento {
                    // Enquanto alguém arrasta a borda, o Windows só entrega estes eventos.
                    WindowEvent::Resized(t) if a.mostrada && t.width > 0 && t.height > 0 => {
                        a.quadro(eventos, true);
                    }
                    _ if resposta.repaint => a.agendar(Instant::now()),
                    _ => {}
                }
            }
        }
        if a.fechar {
            eventos.exit();
        }
    }

    fn about_to_wait(&mut self, eventos: &ActiveEventLoop) {
        if let Some(a) = &mut self.aberta {
            a.conferir(eventos);
            if a.fechar {
                eventos.exit();
            }
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // A janela precisa sumir com o laço de eventos ainda rodando.
        self.aberta = None;
    }
}
