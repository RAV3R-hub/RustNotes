//! Juntar várias categorias irmãs em uma nova, de uma vez.

use std::collections::HashSet;

use eframe::egui::{self, Button, TextEdit};
use rustnotes_core::favoritos::lista::{Categoria, Mudanca};

use super::{NIVEIS, Painel, dialogo, enter_e_esc};

const ALTURA_DA_LISTA: f32 = 260.0;

pub(super) struct Agrupar {
    /// A que foi clicada. As irmãs dela são as outras opções.
    de: String,
    nome: String,
    marcadas: HashSet<String>,
    focar: bool,
}

impl Agrupar {
    pub(super) fn novo(de: String) -> Self {
        Self {
            marcadas: HashSet::from([de.clone()]),
            de,
            nome: String::new(),
            focar: true,
        }
    }
}

impl Painel {
    pub(super) fn dialogo_de_agrupar(&mut self, ctx: &egui::Context) {
        let Some(mut a) = self.agrupar.take() else {
            return;
        };
        // Outra janela pode ter excluído a que foi clicada.
        let Some(clicada) = self.lista.categoria(&a.de) else {
            return;
        };
        let fora = clicada.dentro_de.clone();
        let nivel = self.nivel_de(&a.de);
        // Cada uma desce um nível.
        let cabe = |c: &Categoria| nivel + 1 + self.altura_de(&c.id) <= NIVEIS;
        let irmas: Vec<_> = self.lista.dentro_de(fora.as_deref()).collect();
        let (mut ok, mut cancelar) = enter_e_esc(ctx);
        let titulo = if fora.is_some() {
            "Agrupar em uma nova subcategoria"
        } else {
            "Agrupar em uma nova categoria"
        };
        dialogo(ctx, titulo, |ui| {
            let campo = ui.add(
                TextEdit::singleline(&mut a.nome)
                    .hint_text("Nome da nova")
                    .desired_width(260.0),
            );
            if std::mem::take(&mut a.focar) {
                campo.request_focus();
            }
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(ALTURA_DA_LISTA)
                .show(ui, |ui| {
                    for c in &irmas {
                        let mut marcada = a.marcadas.contains(&c.id);
                        let caixa = egui::Checkbox::new(&mut marcada, &c.nome);
                        if ui.add_enabled(cabe(c), caixa).changed() {
                            if marcada {
                                a.marcadas.insert(c.id.clone());
                            } else {
                                a.marcadas.remove(&c.id);
                            }
                        }
                    }
                });
            if ui.button("Marcar todas").clicked() {
                a.marcadas = irmas.iter().map(|c| c.id.clone()).collect();
            }
            ui.weak("O que está dentro de cada uma vai junto.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                a.marcadas
                    .retain(|m| irmas.iter().any(|c| c.id == *m && cabe(c)));
                let pode = !a.nome.trim().is_empty() && !a.marcadas.is_empty();
                ok |= ui.add_enabled(pode, Button::new("Agrupar")).clicked();
                ok &= pode;
                cancelar |= ui.button("Cancelar").clicked();
            });
        });
        if ok {
            self.mudar(Mudanca::Agrupar {
                nova: Categoria::nova(&a.nome, fora),
                quais: a.marcadas.into_iter().collect(),
            });
        } else if !cancelar {
            self.agrupar = Some(a);
        }
    }
}
