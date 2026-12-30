//! RustNotes: leitor de logs gigantes para Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cpu;
mod disco;
mod extrair;
mod filtros;
mod grafico;
mod icone;
mod leitura;
mod ui;
mod viewer;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{FontData, FontDefinitions, FontFamily};

use grafico::Modo;

/// Usa as letras do Windows; se faltarem, ficam as do `egui`.
pub(crate) fn fontes() -> FontDefinitions {
    let mut fontes = FontDefinitions::default();
    for (nome, arquivo, familia) in [
        ("Consolas", "consola.ttf", FontFamily::Monospace),
        ("Segoe UI", "segoeui.ttf", FontFamily::Proportional),
    ] {
        if let Ok(bytes) = std::fs::read(format!(r"C:\Windows\Fonts\{arquivo}")) {
            let dados = Arc::new(FontData::from_owned(bytes));
            fontes.font_data.insert(nome.into(), dados);
            let familia = fontes.families.entry(familia).or_default();
            familia.insert(0, nome.into());
        }
    }
    fontes
}

/// Opção `--diagnostico`: um arquivo novo na pasta do usuário, só com números.
fn iniciar_diagnostico() -> std::io::Result<PathBuf> {
    let pasta = std::env::home_dir().unwrap_or_default();
    let agora = SystemTime::now().duration_since(UNIX_EPOCH);
    let segundos = agora.unwrap_or_default().as_secs();
    let caminho = pasta.join(format!("rustnotes-diagnostico-{segundos}.csv"));
    rustnotes_core::diagnostico::iniciar(&caminho)?;
    Ok(caminho)
}

fn main() -> ExitCode {
    let inicio = Instant::now();
    let mut arquivos = Vec::new();
    let mut medir = false;
    let mut modo = Modo::Automatico;
    for a in std::env::args_os().skip(1) {
        if a == "--medir" {
            medir = true;
        } else if let Some(m) = Modo::do_argumento(&a) {
            modo = m;
        } else if a == "--diagnostico" {
            if let Err(e) = iniciar_diagnostico() {
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("RustNotes")
                    .set_description(format!("Não foi possível gravar o diagnóstico: {e}"))
                    .show();
            }
        } else {
            arquivos.push(PathBuf::from(a));
        }
    }
    std::thread::spawn(rustnotes_core::pacote::limpar_sobras);
    let resultado = grafico::abrir(modo, move |ctx| {
        ctx.set_fonts(fontes());
        ui::tema::aplicar(ctx);
        let medidor = medir.then(|| ui::Medidor::novo(inicio));
        ui::Janela::nova(ctx, arquivos.clone(), medidor)
    });
    rustnotes_core::diagnostico::descarregar();
    rustnotes_core::gravacao::esperar_parciais(Duration::from_secs(5));
    if let Err(e) = resultado {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("RustNotes")
            .set_description(format!("Não foi possível abrir a janela.\n\n{e}"))
            .show();
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
