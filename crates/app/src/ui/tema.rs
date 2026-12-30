//! Cores, letra e espaçamento da janela, no tema claro e no escuro.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Theme, ThemePreference, vec2};
use rustnotes_core::preferencias::Tema;

pub(super) struct Cores {
    /// Atrás dos nomes das abas.
    pub abas: Color32,
    /// Atrás do texto do arquivo.
    pub fundo: Color32,
    /// Atrás dos números das linhas.
    pub margem: Color32,
    pub barra: Color32,
    pub campo: Color32,
    pub texto: Color32,
    pub fraca: Color32,
    pub linha: Color32,
    pub ativo: Color32,
    pub filtro: Color32,
    pub ao_vivo: Color32,
    pub pausado: Color32,
    pub erro: Color32,
    selecao: Color32,
    /// Sob o mouse.
    pub sobre: Color32,
}

const fn cor(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const ESCURO: Cores = Cores {
    abas: cor(0x121417),
    fundo: cor(0x16181C),
    margem: cor(0x1B1D22),
    barra: cor(0x202329),
    campo: cor(0x121417),
    texto: cor(0xD8DCE2),
    fraca: cor(0x969DA8),
    linha: cor(0x343942),
    ativo: cor(0x569CEB),
    filtro: cor(0xE8BE64),
    ao_vivo: cor(0x4CAF6E),
    pausado: cor(0xE0963C),
    erro: cor(0xF07878),
    selecao: cor(0x1F4E82),
    sobre: cor(0x2C3038),
};

const CLARO: Cores = Cores {
    abas: cor(0xE8EBF0),
    fundo: cor(0xFFFFFF),
    margem: cor(0xF7F8FA),
    barra: cor(0xF1F3F6),
    campo: cor(0xFFFFFF),
    texto: cor(0x20242A),
    fraca: cor(0x5C6470),
    linha: cor(0xD0D5DC),
    ativo: cor(0x1660B8),
    filtro: cor(0x8C5C00),
    ao_vivo: cor(0x146E3C),
    pausado: cor(0x965000),
    erro: cor(0xB82626),
    selecao: cor(0xB4D5FA),
    sobre: cor(0xE3E7EC),
};

/// Faixas de mensagem, sempre com texto branco.
pub(super) const FAIXA_DE_ERRO: Color32 = cor(0x8C2828);
pub(super) const FAIXA_DE_AVISO: Color32 = cor(0x284678);

pub(super) fn cores(ui: &egui::Ui) -> &'static Cores {
    if ui.visuals().dark_mode {
        &ESCURO
    } else {
        &CLARO
    }
}

pub(super) const TEMAS: [(Tema, &str); 3] = [
    (Tema::Claro, "Claro"),
    (Tema::Escuro, "Escuro"),
    (Tema::Windows, "Seguir o Windows"),
];

/// Também muda a barra de título.
pub(super) fn escolher(ctx: &egui::Context, t: Tema) {
    ctx.set_theme(match t {
        Tema::Claro => ThemePreference::Light,
        Tema::Escuro => ThemePreference::Dark,
        Tema::Windows => ThemePreference::System,
    });
}

pub(super) fn escolhido(ctx: &egui::Context) -> Tema {
    match ctx.options(|o| o.theme_preference) {
        ThemePreference::Light => Tema::Claro,
        ThemePreference::Dark => Tema::Escuro,
        ThemePreference::System => Tema::Windows,
    }
}

/// Vale para os dois temas; `escolher` diz qual deles usar.
pub fn aplicar(ctx: &egui::Context) {
    for (tema, c) in [(Theme::Dark, &ESCURO), (Theme::Light, &CLARO)] {
        ctx.style_mut_of(tema, |s| {
            s.spacing.button_padding = vec2(10.0, 4.0);
            let v = &mut s.visuals;
            v.override_text_color = Some(c.texto);
            v.weak_text_color = Some(c.fraca);
            v.panel_fill = c.barra;
            v.window_fill = c.barra;
            v.window_stroke = Stroke::new(1.0, c.linha);
            v.extreme_bg_color = c.campo;
            v.faint_bg_color = c.margem;
            v.error_fg_color = c.erro;
            v.selection.bg_fill = c.selecao;
            v.selection.stroke = Stroke::new(1.0, c.ativo);
            v.hyperlink_color = c.ativo;
            let w = &mut v.widgets;
            w.noninteractive.bg_stroke = Stroke::new(1.0, c.linha);
            for w in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
                w.corner_radius = CornerRadius::same(5);
                w.weak_bg_fill = c.sobre;
                w.bg_stroke = Stroke::new(1.0, c.linha);
            }
            w.inactive.weak_bg_fill = c.barra;
            w.active.bg_stroke = Stroke::new(1.0, c.ativo);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contraste(a: Color32, b: Color32) -> f32 {
        let brilho = |c: Color32| {
            let canal = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * canal(c.r()) + 0.7152 * canal(c.g()) + 0.0722 * canal(c.b())
        };
        let (a, b) = (brilho(a) + 0.05, brilho(b) + 0.05);
        a.max(b) / a.min(b)
    }

    /// O mínimo recomendado para texto é 4,5.
    #[test]
    fn da_para_ler_nos_dois_temas() {
        for c in [&ESCURO, &CLARO] {
            let textos = [
                c.texto, c.fraca, c.ativo, c.filtro, c.ao_vivo, c.pausado, c.erro,
            ];
            for t in textos {
                for f in [c.fundo, c.margem, c.barra, c.campo, c.abas, c.sobre] {
                    let r = contraste(t, f);
                    assert!(r >= 4.5, "{t:?} sobre {f:?}: {r}");
                }
            }
            assert!(contraste(c.texto, c.selecao) >= 4.5);
        }
        assert!(contraste(Color32::BLACK, super::super::FUNDO_DO_DESTAQUE) >= 4.5);
        for f in [FAIXA_DE_ERRO, FAIXA_DE_AVISO] {
            assert!(contraste(Color32::WHITE, f) >= 4.5);
        }
    }
}
