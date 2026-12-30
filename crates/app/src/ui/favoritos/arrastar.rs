//! Arrastar favoritos e categorias dentro da barra.

use eframe::egui::{
    self, Align2, CursorIcon, FontId, Key, LayerId, Modifiers, Order, Pos2, Rect, Stroke, Ui, vec2,
};
use rustnotes_core::favoritos::lista::Mudanca;

use super::super::tema;
use super::{Clique, NIVEIS, Painel};

/// O que está na ponta do mouse.
#[derive(Clone)]
pub(super) enum Alca {
    Favorito(String),
    Categoria(String),
}

pub(super) enum Quem {
    Favorito {
        id: String,
        categoria: Option<String>,
    },
    Categoria(String),
    SemCategoria,
}

pub(super) struct Linha {
    pub onde: Rect,
    pub quem: Quem,
}

/// O que um quadro da barra descobriu enquanto a desenhava.
#[derive(Default)]
pub(super) struct Desenho {
    pub pedido: Option<Clique>,
    pub linhas: Vec<Linha>,
    pub pegou: Option<Alca>,
}

/// Mostra onde vai cair.
enum Marca {
    Entre(Rect, f32),
    Dentro(Rect),
}

impl Painel {
    pub(super) fn arrastar(&mut self, ui: &mut Ui, d: &Desenho) {
        if let Some(a) = &d.pegou
            && !self.so_leitura
        {
            self.arrastando = Some(a.clone());
        }
        let Some(a) = self.arrastando.clone() else {
            return;
        };
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.arrastando = None;
            return;
        }
        let area = ui.clip_rect();
        let pos = ui.ctx().pointer_latest_pos();
        let destino = pos
            .filter(|p| area.contains(*p))
            .and_then(|p| self.destino(&a, &d.linhas, p));
        if !ui.input(|i| i.pointer.any_down()) {
            self.arrastando = None;
            if let Some((m, _)) = destino {
                self.mudar(m);
            }
            return;
        }
        let Some(pos) = pos else {
            return;
        };
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        // Perto da borda, a lista anda.
        let margem = 24.0;
        if pos.y < area.top() + margem {
            ui.scroll_with_delta(vec2(0.0, 6.0));
            ui.ctx().request_repaint();
        } else if pos.y > area.bottom() - margem {
            ui.scroll_with_delta(vec2(0.0, -6.0));
            ui.ctx().request_repaint();
        }
        let ativo = tema::cores(ui).ativo;
        match destino {
            Some((_, Marca::Entre(linha, y))) => {
                ui.painter()
                    .hline(linha.x_range(), y, Stroke::new(2.0, ativo));
            }
            Some((_, Marca::Dentro(onde))) => {
                let borda = Stroke::new(1.5, ativo);
                ui.painter()
                    .rect_stroke(onde, 4.0, borda, egui::StrokeKind::Inside);
            }
            None => {}
        }
        let nome = match &a {
            Alca::Favorito(id) => self.item(id).map(|i| &i.favorito.nome),
            Alca::Categoria(id) => self.lista.categoria(id).map(|c| &c.nome),
        };
        let camada = LayerId::new(Order::Tooltip, egui::Id::unique("arrastando"));
        ui.ctx().layer_painter(camada).text(
            pos + vec2(14.0, 4.0),
            Align2::LEFT_TOP,
            nome.map_or("", |n| n),
            FontId::proportional(14.0),
            ativo,
        );
    }

    /// Só um lugar que muda alguma coisa.
    fn destino(&self, a: &Alca, linhas: &[Linha], pos: Pos2) -> Option<(Mudanca, Marca)> {
        let (m, marca) = match a {
            Alca::Favorito(id) => self.destino_do_favorito(id, linhas, pos),
            Alca::Categoria(id) => self.destino_da_categoria(id, linhas, pos),
        }?;
        self.lista.clone().aplicar(&m).then_some((m, marca))
    }

    fn destino_do_favorito(
        &self,
        id: &str,
        linhas: &[Linha],
        pos: Pos2,
    ) -> Option<(Mudanca, Marca)> {
        let mover = |para: Option<String>, antes_de: Option<String>| Mudanca::MoverFavorito {
            id: id.into(),
            para,
            antes_de,
        };
        let Some(l) = sob(linhas, pos) else {
            return no_fim(linhas, pos).map(|m| (mover(None, None), m));
        };
        Some(match &l.quem {
            Quem::Favorito {
                id: outro,
                categoria,
            } => {
                if pos.y < l.onde.center().y {
                    let marca = Marca::Entre(l.onde, l.onde.top());
                    return Some((mover(categoria.clone(), Some(outro.clone())), marca));
                }
                let irmaos = self.lista.favoritos_em(categoria.as_deref());
                let seguinte = irmaos.skip_while(|f| f.id != *outro).skip(1);
                let seguinte = seguinte.map(|f| &f.id).find(|f| *f != id);
                let marca = Marca::Entre(l.onde, l.onde.bottom());
                (mover(categoria.clone(), seguinte.cloned()), marca)
            }
            Quem::Categoria(c) => (mover(Some(c.clone()), None), Marca::Dentro(l.onde)),
            Quem::SemCategoria => (mover(None, None), Marca::Dentro(l.onde)),
        })
    }

    fn destino_da_categoria(
        &self,
        id: &str,
        linhas: &[Linha],
        pos: Pos2,
    ) -> Option<(Mudanca, Marca)> {
        let mover = |para: Option<String>, antes_de: Option<String>| Mudanca::MoverCategoria {
            id: id.into(),
            para,
            antes_de,
        };
        let Some(l) = sob(linhas, pos) else {
            return no_fim(linhas, pos).map(|m| (mover(None, None), m));
        };
        let Quem::Categoria(alvo) = &l.quem else {
            return None;
        };
        let altura = self.altura_de(id);
        let nivel = self.nivel_de(alvo);
        let ao_lado = nivel + altura <= NIVEIS;
        let dentro = nivel + 1 + altura <= NIVEIS;
        let fracao = (pos.y - l.onde.top()) / l.onde.height();
        if dentro && (!ao_lado || (0.25..0.75).contains(&fracao)) {
            return Some((mover(Some(alvo.clone()), None), Marca::Dentro(l.onde)));
        }
        if !ao_lado {
            return None;
        }
        let fora = self.lista.categoria(alvo)?.dentro_de.clone();
        if fracao < 0.5 {
            let marca = Marca::Entre(l.onde, l.onde.top());
            return Some((mover(fora, Some(alvo.clone())), marca));
        }
        let irmas = self.lista.dentro_de(fora.as_deref());
        let seguinte = irmas.skip_while(|c| c.id != *alvo).skip(1);
        let seguinte = seguinte.map(|c| &c.id).find(|c| *c != id).cloned();
        // Depois de tudo o que está dentro dela.
        let ramo = self.lista.ramo(alvo);
        let dela = |l: &&Linha| match &l.quem {
            Quem::Categoria(c) => ramo.contains(c),
            Quem::Favorito { categoria, .. } => {
                categoria.as_ref().is_some_and(|c| ramo.contains(c))
            }
            Quem::SemCategoria => false,
        };
        let ultima = linhas.iter().rfind(dela).unwrap_or(l);
        let marca = Marca::Entre(l.onde, ultima.onde.bottom());
        Some((mover(fora, seguinte), marca))
    }

    /// Quantos níveis ela ocupa, contando o dela.
    pub(super) fn altura_de(&self, id: &str) -> usize {
        let ramo = self.lista.ramo(id);
        let fundo = ramo.iter().map(|c| self.nivel_de(c)).max();
        fundo.unwrap_or(0) + 1 - self.nivel_de(id)
    }

    /// A de fora é 0.
    pub(super) fn nivel_de(&self, id: &str) -> usize {
        let fora = self.lista.categoria(id).and_then(|c| c.dentro_de.as_ref());
        fora.map_or(0, |f| self.nivel_de(f) + 1)
    }
}

fn sob(linhas: &[Linha], pos: Pos2) -> Option<&Linha> {
    // Um ponto de folga: há um espaço entre as linhas.
    let dentro = |l: &&Linha| (l.onde.top()..l.onde.bottom() + 1.0).contains(&pos.y);
    linhas.iter().find(dentro)
}

/// Abaixo de tudo é fora de qualquer categoria.
fn no_fim(linhas: &[Linha], pos: Pos2) -> Option<Marca> {
    let ultima = linhas.last()?.onde;
    (pos.y >= ultima.bottom()).then(|| Marca::Entre(ultima, ultima.bottom()))
}
