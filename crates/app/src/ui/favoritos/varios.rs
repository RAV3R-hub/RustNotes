//! Vários favoritos de uma vez: cadastrar os logs de uma pasta e abrir os de uma categoria.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::Instant;

use eframe::egui::{self, Button, Key, Modifiers, TextEdit, vec2};
use rustnotes_core::favoritos::conferente::{Falha, Situacao};
use rustnotes_core::favoritos::explorador::{Andamento, Conteudo, Exploracao, Grupo};
use rustnotes_core::favoritos::lista::{Favorito, Mudanca};
use rustnotes_core::favoritos::modelo::Dia;

use super::super::tema;
use super::{Painel, dialogo, escolher_categoria, falhou, nome_sugerido, normal};

const LARGURA_DO_DIALOGO: f32 = 480.0;
const ALTURA_DA_LISTA: f32 = 280.0;
/// Quantos dos que não abriram cabem no aviso.
const NO_AVISO: usize = 12;

/// Escolher logs de uma pasta.
pub(super) struct Varios {
    categoria: Option<String>,
    pasta: String,
    procurar: String,
    focar: bool,
    andando: Option<Exploracao>,
    /// A pasta que foi lida, que pode não ser mais a que está escrita.
    lida: Option<(PathBuf, Result<Conteudo, Falha>)>,
    marcados: HashSet<usize>,
}

impl Varios {
    pub fn novo(categoria: Option<String>) -> Self {
        Self {
            categoria,
            pasta: String::new(),
            procurar: String::new(),
            focar: true,
            andando: None,
            lida: None,
            marcados: HashSet::new(),
        }
    }

    fn pasta(&self) -> PathBuf {
        self.pasta.trim().trim_matches('"').into()
    }
}

fn detalhe(g: &Grupo) -> String {
    match (g.recente, g.arquivos) {
        (None, _) => "nome fixo".into(),
        (Some(d), 1) => format!("1 arquivo, de {d}"),
        (Some(d), n) => format!("{n} arquivos, o último de {d}"),
    }
}

impl Painel {
    pub(super) fn dialogo_de_varios(&mut self, ctx: &egui::Context) {
        let Some(mut v) = self.varios.take() else {
            return;
        };
        let escolhida = self.pasta_escolhida.lock();
        let escolhida = escolhida.unwrap_or_else(PoisonError::into_inner).take();
        let mut listar = false;
        if let Some(p) = escolhida {
            v.pasta = p.display().to_string();
            listar = true;
        }
        let agora = Instant::now();
        if let Some(x) = &v.andando {
            match x.andamento(agora) {
                Andamento::Listando => {
                    ctx.request_repaint_after(x.limite().saturating_duration_since(agora));
                }
                Andamento::Pronta(r) => {
                    v.lida = Some((v.pasta(), r));
                    v.andando = None;
                }
            }
        }
        let (enter, mut cancelar) = ctx.input_mut(|i| {
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            (enter, i.consume_key(Modifiers::NONE, Key::Escape))
        });
        listar |= enter;
        let (mut escolher, mut salvar) = (false, false);
        dialogo(ctx, "Adicionar vários de uma pasta", |ui| {
            ui.set_width(LARGURA_DO_DIALOGO);
            ui.horizontal(|ui| {
                let parado = v.andando.is_none();
                let campo = TextEdit::singleline(&mut v.pasta)
                    .hint_text(r"\\servidor\logs")
                    .margin(vec2(8.0, 5.0))
                    .desired_width(300.0);
                let campo = ui.add_enabled(parado, campo);
                if std::mem::take(&mut v.focar) {
                    campo.request_focus();
                }
                listar |= ui.add_enabled(parado, Button::new("Listar")).clicked();
                escolher = ui.add_enabled(parado, Button::new("Escolher…")).clicked();
            });
            ui.horizontal(|ui| {
                ui.label("Categoria");
                escolher_categoria(ui, &mut v.categoria, &self.lugares());
            });
            ui.separator();
            // Altura fixa: a lista que chega não tira os botões do lugar.
            ui.allocate_ui(vec2(LARGURA_DO_DIALOGO, ALTURA_DA_LISTA + 60.0), |ui| {
                ui.set_min_height(ALTURA_DA_LISTA + 60.0);
                self.grupos(ui, &mut v);
            });
            ui.horizontal(|ui| {
                let n = v.marcados.len();
                let texto = match n {
                    0 => "Adicionar".into(),
                    n => format!("Adicionar {n}"),
                };
                let pode = n > 0 && !self.so_leitura;
                salvar = ui.add_enabled(pode, Button::new(texto)).clicked();
                cancelar |= ui.button("Cancelar").clicked();
            });
        });
        if escolher {
            self.escolher_no_windows(ctx, true);
        }
        if listar && v.andando.is_none() && v.pasta().is_absolute() {
            v.lida = None;
            v.marcados.clear();
            v.andando = Some(self.explorador.explorar(&v.pasta(), agora));
            ctx.request_repaint();
        }
        if salvar && let Some((pasta, Ok(c))) = &v.lida {
            let marcados = c.grupos.iter().enumerate();
            let marcados = marcados.filter(|(i, _)| v.marcados.contains(i));
            let novos = marcados.map(|(_, g)| {
                let nome = nome_sugerido(pasta, &g.modelo);
                Favorito::novo(&nome, v.categoria.clone(), pasta.clone(), &g.modelo)
            });
            let novos = novos.collect();
            self.mudar(Mudanca::Incluir(novos));
        } else if !cancelar {
            self.varios = Some(v);
        }
    }

    fn grupos(&self, ui: &mut egui::Ui, v: &mut Varios) {
        if v.andando.is_some() {
            ui.weak("Lendo a pasta…");
            return;
        }
        let Some((pasta, lida)) = &v.lida else {
            ui.weak("Escreva ou escolha uma pasta. Cada log aparece uma vez, sem repetir os dias.");
            return;
        };
        let c = match lida {
            Ok(c) => c,
            Err(f) => {
                ui.colored_label(tema::cores(ui).erro, falhou(*f, pasta));
                return;
            }
        };
        if c.grupos.is_empty() {
            ui.weak("Não há arquivos nesta pasta.");
            return;
        }
        ui.add(
            TextEdit::singleline(&mut v.procurar)
                .hint_text("Procurar na lista")
                .margin(vec2(8.0, 5.0))
                .desired_width(300.0),
        );
        if c.cortado {
            ui.weak("A pasta tem nomes demais, e a lista não está completa.");
        }
        let chave = |p: &std::path::Path, m: &str| (normal(p), m.to_lowercase());
        let itens = self.itens.iter().map(|i| &i.favorito);
        let ja: HashSet<_> = itens.map(|f| chave(&f.pasta, &f.modelo)).collect();
        let procurar = v.procurar.trim().to_lowercase();
        let visiveis: Vec<usize> = (0..c.grupos.len())
            .filter(|i| {
                let texto = c.grupos[*i].modelo.texto().to_lowercase();
                texto.contains(&procurar)
            })
            .collect();
        let altura = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .max_height(ALTURA_DA_LISTA)
            .auto_shrink(false)
            .show_rows(ui, altura, visiveis.len(), |ui, faixa| {
                for &i in &visiveis[faixa] {
                    let g = &c.grupos[i];
                    let existe = ja.contains(&chave(pasta, g.modelo.texto()));
                    ui.horizontal(|ui| {
                        let mut marcado = existe || v.marcados.contains(&i);
                        let caixa = egui::Checkbox::new(&mut marcado, g.modelo.texto());
                        if ui.add_enabled(!existe, caixa).changed() {
                            if marcado {
                                v.marcados.insert(i);
                            } else {
                                v.marcados.remove(&i);
                            }
                        }
                        ui.weak(if existe {
                            "já está nos favoritos".into()
                        } else {
                            detalhe(g)
                        });
                    });
                }
            });
    }

    /// Abre o de hoje de cada favorito da categoria, inclusive nas subcategorias.
    pub(super) fn abrir_a_categoria(&mut self, id: &str) {
        let ramo = self.lista.ramo(id);
        let dentro = |f: &Favorito| f.categoria.as_ref().is_some_and(|c| ramo.contains(c));
        let itens: Vec<_> = self.itens.iter().filter(|i| dentro(&i.favorito)).collect();
        for i in &itens {
            if let Ok(a) = &i.alvo
                && self
                    .resposta(i)
                    .is_some_and(|r| r.situacao != Situacao::Encontrado)
            {
                self.conferente.ja(&a.pasta);
            }
        }
        self.abrindo = Some(itens.iter().map(|i| i.favorito.id.clone()).collect());
    }

    /// Espera todas as respostas, para as abas abrirem na ordem da barra.
    pub(super) fn atender_a_categoria(&mut self, hoje: Dia) {
        let Some(ids) = &self.abrindo else {
            return;
        };
        let mut abrir = Vec::new();
        let mut faltaram = Vec::new();
        for i in ids.iter().filter_map(|id| self.item(id)) {
            let nome = i.favorito.nome.clone();
            let a = match &i.alvo {
                Ok(a) => a,
                Err(e) => {
                    faltaram.push((nome, (*e).to_owned()));
                    continue;
                }
            };
            let r = self.conferente.resposta(a, hoje, Instant::now());
            match (r.situacao, r.nome) {
                (Situacao::Encontrado, Some(n)) => abrir.push(a.pasta.join(n)),
                _ if r.conferindo => return,
                (Situacao::Falhou(f), _) => faltaram.push((nome, falhou(f, &a.pasta))),
                _ => {
                    let motivo = format!("Não encontrado: {}", a.modelo.nome_em(hoje));
                    faltaram.push((nome, motivo));
                }
            }
        }
        self.abrindo = None;
        self.abrir.extend(abrir);
        self.faltaram = faltaram;
    }

    pub(super) fn dialogo_da_categoria_aberta(&mut self, ctx: &egui::Context) {
        let esc =
            |ctx: &egui::Context| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if self.abrindo.is_some() {
            let mut cancelar = esc(ctx);
            dialogo(ctx, "Abrindo os logs de hoje", |ui| {
                ui.label("Verificando as pastas…");
                cancelar |= ui.button("Cancelar").clicked();
            });
            if cancelar {
                self.abrindo = None;
            }
        } else if !self.faltaram.is_empty() {
            let mut fechar = esc(ctx);
            dialogo(ctx, "Alguns logs de hoje não abriram", |ui| {
                for (nome, motivo) in self.faltaram.iter().take(NO_AVISO) {
                    ui.strong(nome);
                    ui.label(motivo);
                }
                if self.faltaram.len() > NO_AVISO {
                    ui.weak(format!("E mais {}.", self.faltaram.len() - NO_AVISO));
                }
                ui.add_space(6.0);
                fechar |= ui.button("Fechar").clicked();
            });
            if fechar {
                self.faltaram.clear();
            }
        }
    }
}
