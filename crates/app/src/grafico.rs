//! Escolhe como desenhar a janela.
//!
//! OpenGL nativo foi escolhido para manter a memória abaixo de 200 MB. Sem OpenGL 2.0, o
//! desenho é feito pela CPU.

use std::cell::Cell;
use std::ffi::OsStr;
use std::rc::Rc;
use std::sync::Mutex;

use eframe::UserEvent;
use eframe::egui::{self, Id, ViewportBuilder};
use winit::event_loop::EventLoop;
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;

use crate::cpu;
use crate::icone;
use crate::ui::Janela;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modo {
    /// OpenGL e, se ele não abrir, CPU.
    Automatico,
    OpenGl,
    Cpu,
}

impl Modo {
    /// `--grafico=opengl` ou `--grafico=cpu`.
    pub fn do_argumento(a: &OsStr) -> Option<Self> {
        match a.to_str()?.strip_prefix("--grafico=")? {
            "opengl" => Some(Self::OpenGl),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }
}

/// O `eframe` só conta por aqui por que fechou, quando não é ele que cria o laço de eventos.
struct Registro;

static ULTIMO_ERRO: Mutex<Option<String>> = Mutex::new(None);

impl log::Log for Registro {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.level() == log::Level::Error && m.target().starts_with("eframe")
    }

    fn log(&self, r: &log::Record<'_>) {
        if self.enabled(r.metadata())
            && let Some(e) = motivo(&r.args().to_string())
            && let Ok(mut ultimo) = ULTIMO_ERRO.lock()
        {
            *ultimo = Some(e.into());
        }
    }

    fn flush(&self) {}
}

fn motivo(mensagem: &str) -> Option<&str> {
    mensagem
        .strip_prefix("Exiting because of error: ")
        .map(str::trim)
}

fn moldura() -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title("RustNotes")
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([480.0, 240.0])
        .with_drag_and_drop(true)
        // Sem isto, o `eframe` põe o ícone dele. O nosso entra depois, em `icone.rs`.
        .with_icon(egui::IconData::default())
}

fn marca() -> Id {
    Id::unique("desenho pela CPU")
}

pub fn pela_cpu(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(marca())).unwrap_or(false)
}

/// O que tentar, em ordem. Cada tentativa só diz se a janela chegou a abrir.
fn tentar(
    modo: Modo,
    mut opengl: impl FnMut() -> (bool, Result<(), String>),
    mut cpu: impl FnMut() -> Result<(), String>,
) -> Result<(), String> {
    if modo == Modo::Cpu {
        return cpu().map_err(|e| format!("Desenho pela CPU: {e}"));
    }
    let (abriu, fim) = opengl();
    match fim {
        // Depois de aberta, a janela pode ter trabalho em andamento: não recomeça sozinha.
        Err(e) if abriu || modo == Modo::OpenGl => Err(format!("OpenGL: {e}")),
        Err(e) => cpu().map_err(|c| format!("OpenGL: {e}\nDesenho pela CPU: {c}")),
        Ok(()) => Ok(()),
    }
}

/// Só volta quando a janela for fechada.
pub fn abrir(modo: Modo, criar: impl Fn(&egui::Context) -> Janela + 'static) -> Result<(), String> {
    // Só falha se já houver um registro, e ninguém mais cria um.
    if log::set_logger(&Registro).is_ok() {
        log::set_max_level(log::LevelFilter::Error);
    }
    let criar = Rc::new(criar);
    let eventos = EventLoop::<UserEvent>::with_user_event().build();
    // O `winit` só permite um por programa: os dois modos usam o mesmo.
    let eventos = std::cell::RefCell::new(eventos.map_err(|e| e.to_string())?);
    let opengl = || {
        let abriu = Rc::new(Cell::new(false));
        let (aviso, criar) = (abriu.clone(), criar.clone());
        let opcoes = eframe::NativeOptions {
            renderer: eframe::Renderer::Glow,
            viewport: moldura(),
            ..Default::default()
        };
        let mut eventos = eventos.borrow_mut();
        let mut app = eframe::create_native(
            "RustNotes",
            opcoes,
            Box::new(move |cc| {
                aviso.set(true);
                icone::por(cc);
                Ok(Box::new(criar(&cc.egui_ctx)))
            }),
            &eventos,
        );
        let fim = eventos.run_app_on_demand(&mut app);
        drop(app);
        let erro = ULTIMO_ERRO.lock().ok().and_then(|mut e| e.take());
        let fim = match (erro, fim) {
            (Some(e), _) => Err(e),
            (None, Err(e)) => Err(e.to_string()),
            (None, Ok(())) if !abriu.get() => Err("a janela não abriu".into()),
            (None, Ok(())) => Ok(()),
        };
        (abriu.get(), fim)
    };
    let pela_cpu = || {
        let criar = criar.clone();
        let criar = move |ctx: &egui::Context| {
            ctx.data_mut(|d| d.insert_temp(marca(), true));
            criar(ctx)
        };
        cpu::abrir(&mut eventos.borrow_mut(), moldura(), Box::new(criar))
    };
    tentar(modo, opengl, pela_cpu)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEM: &str = "egui_glow requires opengl 2.0+.";

    fn ordem(
        modo: Modo,
        abriu: bool,
        gl: bool,
        cpu: bool,
    ) -> (Vec<&'static str>, Result<(), String>) {
        let feito = std::cell::RefCell::new(Vec::new());
        let r = tentar(
            modo,
            || {
                feito.borrow_mut().push("opengl");
                (abriu, if gl { Ok(()) } else { Err(SEM.into()) })
            },
            || {
                feito.borrow_mut().push("cpu");
                if cpu {
                    Ok(())
                } else {
                    Err("sem janela".into())
                }
            },
        );
        (feito.into_inner(), r)
    }

    #[test]
    fn sem_opengl_a_cpu_assume() {
        let r = ordem(Modo::Automatico, false, false, true);
        assert_eq!(r, (vec!["opengl", "cpu"], Ok(())));
    }

    #[test]
    fn com_opengl_a_cpu_nem_e_tentada() {
        let r = ordem(Modo::Automatico, true, true, true);
        assert_eq!(r, (vec!["opengl"], Ok(())));
    }

    #[test]
    fn depois_de_aberta_uma_falha_nao_recomeca() {
        let (feito, r) = ordem(Modo::Automatico, true, false, true);
        assert_eq!(feito, ["opengl"]);
        assert_eq!(r.unwrap_err(), format!("OpenGL: {SEM}"));
    }

    #[test]
    fn modo_forcado_nao_troca() {
        assert_eq!(ordem(Modo::OpenGl, false, false, true).0, ["opengl"]);
        assert_eq!(ordem(Modo::Cpu, false, true, true), (vec!["cpu"], Ok(())));
    }

    #[test]
    fn se_nada_abrir_diz_tudo_o_que_tentou() {
        let (_, r) = ordem(Modo::Automatico, false, false, false);
        let e = r.unwrap_err();
        assert_eq!(e, format!("OpenGL: {SEM}\nDesenho pela CPU: sem janela"));
    }

    #[test]
    fn argumentos() {
        let modo = |a: &str| Modo::do_argumento(OsStr::new(a));
        assert_eq!(modo("--grafico=cpu"), Some(Modo::Cpu));
        assert_eq!(modo("--grafico=opengl"), Some(Modo::OpenGl));
        assert_eq!(modo("--grafico=outro"), None);
        assert_eq!(modo("app.log"), None);
    }

    #[test]
    fn motivo_do_eframe() {
        let m = "Exiting because of error: egui_glow: OpenGL: egui_glow requires opengl 2.0+. ";
        assert_eq!(
            motivo(m),
            Some("egui_glow: OpenGL: egui_glow requires opengl 2.0+.")
        );
        assert_eq!(motivo("outra coisa"), None);
    }
}
