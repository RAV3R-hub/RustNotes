//! O texto selecionado com o mouse: onde começa, onde termina e como aparece.

use eframe::egui::text_selection::LabelSelectionState;
use rustnotes_core::copia::{Faixa, Ponto};
use rustnotes_core::document::Row;

use super::*;
use crate::leitura::{Comando, Marcado, Versao};

/// Linhas por segundo ao arrastar para fora da borda: no mínimo, por pixel e no máximo.
const ROLAGEM: [f32; 3] = [10.0, 1.0, 400.0];
/// Mais que isto não se acumula enquanto as linhas novas não chegam.
const TELAS_ACUMULADAS: f32 = 2.0;

/// Um caractere, uma palavra ou um ponto entre dois caracteres.
type Pedaco = (Ponto, Ponto);

pub(super) struct Selecao {
    versao: Versao,
    /// Onde a seleção começou; ela sempre inclui este pedaço.
    ancora: Pedaco,
    /// Onde o mouse está.
    foco: Pedaco,
    /// Pega linhas inteiras, porque começou na margem.
    linhas: bool,
    /// Números das linhas de `ancora` e de `foco`, se são conhecidos.
    numeros: [Option<u64>; 2],
}

impl Selecao {
    pub fn vale(&self, vista: &Vista) -> bool {
        self.versao == vista.versao
    }

    pub fn tudo(vista: &Vista) -> Self {
        let ponto = |linha| Ponto {
            linha,
            caractere: 0,
        };
        Self {
            versao: vista.versao,
            ancora: (ponto(0), ponto(0)),
            foco: (ponto(vista.tamanho), ponto(vista.tamanho)),
            linhas: false,
            numeros: [None; 2],
        }
    }

    /// O cursor da edição, com o que ele seleciona.
    pub fn entre(vista: &Vista, ancora: Ponto, foco: Ponto) -> Self {
        Self {
            versao: vista.versao,
            ancora: (ancora, ancora),
            foco: (foco, foco),
            linhas: false,
            numeros: [None; 2],
        }
    }

    /// `None` se não há nada selecionado.
    pub fn faixa(&self) -> Option<Faixa> {
        let f = self.marcado().faixa;
        (self.linhas || f.de < f.ate).then_some(f)
    }

    /// Mesmo que nada esteja selecionado.
    pub fn marcado(&self) -> Marcado {
        Marcado {
            faixa: Faixa {
                de: self.ancora.0.min(self.foco.0),
                ate: self.ancora.1.max(self.foco.1),
                linhas_inteiras: self.linhas,
            },
            ao_contrario: self.foco.0 < self.ancora.0,
            versao: self.versao,
        }
    }

    /// Onde o cursor da edição aparece.
    pub fn cursor(&self) -> Ponto {
        if self.foco.0 < self.ancora.0 {
            self.foco.0
        } else {
            self.foco.1
        }
    }

    /// Quais caracteres de cada linha da tela estão selecionados. O fim pode passar do último
    /// caractere: a quebra também está selecionada.
    pub fn marcados(&self, linhas: &[Row]) -> Vec<Option<Range<usize>>> {
        let Some(f) = self.faixa() else {
            return vec![None; linhas.len()];
        };
        if !self.linhas {
            let marcar = |l: &Row| {
                let dentro = f.de.linha <= l.offset && l.offset <= f.ate.linha;
                let de = if l.offset == f.de.linha {
                    f.de.caractere
                } else {
                    0
                };
                let ate = if l.offset == f.ate.linha {
                    f.ate.caractere
                } else {
                    usize::MAX
                };
                (dentro && de < ate).then_some(de..ate)
            };
            return linhas.iter().map(marcar).collect();
        }
        let mut dentro: Vec<bool> = linhas
            .iter()
            .map(|l| {
                let mesma = l.line.is_some() && self.numeros.contains(&l.line);
                mesma || f.de.linha <= l.offset && l.offset <= f.ate.linha
            })
            .collect();
        // As outras partes de uma linha longa também fazem parte dela.
        for i in 1..linhas.len() {
            dentro[i] |= linhas[i].continuation && dentro[i - 1];
        }
        for i in (1..linhas.len()).rev() {
            dentro[i - 1] |= linhas[i].continuation && dentro[i];
        }
        let marcar = |d: bool| d.then_some(0..usize::MAX);
        dentro.into_iter().map(marcar).collect()
    }
}

/// Um lugar da tela, em linhas e caracteres.
struct Lugar {
    pedaco: Pedaco,
    linha: usize,
    /// Caractere embaixo do mouse, e não o ponto mais próximo.
    sob: usize,
}

/// A linha em que alguém clicou com o botão direito.
pub(super) struct LinhaDoMenu {
    versao: Versao,
    ponto: Ponto,
}

/// O que o menu da linha faz no texto que está sendo editado.
#[derive(Clone, Copy)]
enum DoMenu {
    Recortar,
    Copiar,
    Colar,
}

/// Onde as linhas estão desenhadas.
pub(super) struct Area {
    pub corpo: Rect,
    pub texto: Rect,
    pub fonte: FontId,
    pub largura_do_caractere: f32,
}

impl Area {
    fn lugar(&self, ui: &egui::Ui, recortes: &Recortes, pos: egui::Pos2) -> Option<Lugar> {
        let linhas = &recortes.vista.linhas;
        let y = (pos.y - self.corpo.top() - FOLGA) / ALTURA_DA_LINHA;
        let linha = (y.max(0.0) as usize).min(linhas.len().checked_sub(1)?);
        let l = &linhas[linha];
        let (perto, sob) = if y >= linhas.len() as f32 {
            (usize::MAX, usize::MAX) // abaixo da última linha
        } else {
            let desenho = self.desenho(ui, &recortes.linhas[linha].0);
            let x = pos.x - self.texto.left();
            let indice = desenho.cursor_from_pos(vec2(x, 1.0)).index.0;
            let depois = desenho.pos_from_cursor(CCursor::new(indice)).left() > x;
            (indice, indice.saturating_sub(usize::from(depois)))
        };
        let caractere = |c: usize| caractere_na_coluna(&l.text, recortes.coluna.saturating_add(c));
        let ponto = Ponto {
            linha: l.offset,
            caractere: caractere(perto),
        };
        Some(Lugar {
            pedaco: (ponto, ponto),
            linha,
            sob: caractere(sob),
        })
    }

    fn desenho(&self, ui: &egui::Ui, linha: &str) -> Arc<egui::Galley> {
        // A cor não muda as posições.
        ui.painter()
            .layout_no_wrap(linha.to_owned(), self.fonte.clone(), Color32::WHITE)
    }

    /// Pinta o fundo dos caracteres `marcados` da linha desenhada em `onde`.
    pub fn pintar(
        &self,
        ui: &egui::Ui,
        onde: egui::Pos2,
        (texto, recorte): (&str, &str),
        coluna: usize,
        marcados: &Range<usize>,
    ) {
        let desenho = self.desenho(ui, recorte);
        let n = recorte.chars().count();
        let x = |caractere: usize| {
            let c = match caractere {
                0 => 0,
                usize::MAX => n + 1,
                c => coluna_do_caractere(texto, c).saturating_sub(coluna),
            };
            let quebra = if c > n && caractere == usize::MAX {
                self.largura_do_caractere / 2.0
            } else {
                0.0
            };
            desenho.pos_from_cursor(CCursor::new(c.min(n))).left() + quebra
        };
        let (de, ate) = (x(marcados.start), x(marcados.end));
        let faixa = Rect::from_min_max(
            pos2(onde.x + de, onde.y),
            pos2(onde.x + ate, onde.y + ALTURA_DA_LINHA),
        );
        let cor = ui.visuals().selection.bg_fill;
        let pintor = ui.painter().with_clip_rect(self.texto);
        pintor.rect_filled(faixa, 0.0, cor);
    }
}

impl Area {
    /// Um traço antes do `caractere` da linha desenhada em `y`.
    pub fn cursor(
        &self,
        ui: &egui::Ui,
        y: f32,
        (texto, recorte): (&str, &str),
        coluna: usize,
        caractere: usize,
    ) {
        let Some(c) = coluna_do_caractere(texto, caractere).checked_sub(coluna) else {
            return;
        };
        if c > recorte.chars().count() {
            return;
        }
        let desenho = self.desenho(ui, recorte);
        let x = self.texto.left() + desenho.pos_from_cursor(CCursor::new(c)).left();
        let traco = Rect::from_min_size(pos2(x, y), vec2(2.0, ALTURA_DA_LINHA));
        // No começo da linha, o traço não pode ficar cortado.
        let pintor = ui.painter().with_clip_rect(self.corpo);
        pintor.rect_filled(traco, 0.0, tema::cores(ui).texto);
    }
}

pub(crate) fn coluna_do_caractere(texto: &str, n: usize) -> usize {
    let antes = texto.chars().take(n);
    antes.fold(0, |col, c| col + largura_em(col, c))
}

/// O ponto entre caracteres mais próximo da coluna; no máximo, o fim do texto.
pub(crate) fn caractere_na_coluna(texto: &str, coluna: usize) -> usize {
    let mut atual = 0;
    let mut n = 0;
    for c in texto.chars() {
        let largura = largura_em(atual, c);
        if coluna < atual + largura.div_ceil(2) {
            break;
        }
        atual += largura;
        n += 1;
    }
    n
}

/// Os caracteres da palavra que contém o caractere `i`, ou só ele, se for um sinal.
fn palavra(texto: &str, i: usize) -> Range<usize> {
    let tipo = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    let mut de = 0;
    let mut anterior = None;
    for (k, c) in texto.chars().enumerate() {
        let este = tipo(c);
        if este == 2 || anterior != Some(este) {
            if k > i {
                return de..k;
            }
            de = k;
        }
        anterior = Some(este);
    }
    let n = texto.chars().count();
    if i < n { de..n } else { n..n }
}

impl Aba {
    /// Clicar, arrastar e rolar além da borda.
    pub(super) fn mouse_na_selecao(&mut self, ui: &egui::Ui, vista: &Arc<Vista>, area: &Area) {
        let id = ui.scope_id().with("selecao");
        let resposta = ui.interact(area.corpo, id, Sense::click_and_drag());
        let (pos, apertou, shift, tempo) = ui.input(|i| {
            let p = &i.pointer;
            let pos = p.interact_pos().or(p.latest_pos());
            (pos, p.primary_pressed(), i.modifiers.shift, i.stable_dt)
        });
        let Some(pos) = pos else {
            return;
        };
        if resposta.hovered() && area.texto.contains(pos) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if resposta.secondary_clicked() {
            self.abrir_menu(ui, vista, area, pos);
        }
        if self.menu.is_some() {
            let mut acao = None;
            resposta.context_menu(|ui| acao = self.menu_da_linha(ui, vista));
            match acao {
                Some(DoMenu::Colar) => self.colar(ui.ctx()),
                Some(DoMenu::Recortar) => self.mandar(Comando::Recortar),
                Some(DoMenu::Copiar) => self.copiar(),
                None => {}
            }
        }
        let apertou = apertou && (resposta.is_pointer_button_down_on() || resposta.clicked());
        let arrasta = resposta.dragged_by(egui::PointerButton::Primary)
            || resposta.drag_stopped_by(egui::PointerButton::Primary);
        let varios = resposta.double_clicked() || resposta.triple_clicked();
        if !(apertou || arrasta || varios) {
            self.resto_da_selecao = 0.0;
            self.rolou_com = None;
            return;
        }
        let Some(recortes) = &self.recortes else {
            return;
        };
        let Some(lugar) = area.lugar(ui, recortes, pos) else {
            return;
        };
        let linha = &vista.linhas[lugar.linha];
        let na_margem = pos.x < area.texto.left();
        if apertou {
            // Arrastar não é um clique, e o Ctrl+C ainda iria para o campo de busca.
            ui.ctx().memory_mut(|m| m.stop_text_input());
            match &mut self.selecao {
                Some(s) if shift => {
                    s.foco = lugar.pedaco;
                    s.numeros[1] = linha.line;
                    s.linhas |= na_margem;
                }
                s => {
                    *s = Some(Selecao {
                        versao: vista.versao,
                        ancora: lugar.pedaco,
                        foco: lugar.pedaco,
                        linhas: na_margem,
                        numeros: [linha.line; 2],
                    });
                }
            }
        }
        let Some(s) = &mut self.selecao else {
            return;
        };
        if arrasta {
            s.foco = lugar.pedaco;
            s.numeros[1] = linha.line;
        }
        if varios && !shift && !s.linhas {
            if resposta.triple_clicked() {
                s.linhas = true;
            } else {
                let p = palavra(&linha.text, lugar.sob);
                let ponto = |caractere| Ponto {
                    linha: linha.offset,
                    caractere,
                };
                s.ancora = (ponto(p.start), ponto(p.end));
                s.foco = s.ancora;
            }
        }
        let so_linhas = s.linhas;
        self.pausar_com_selecao(vista);
        self.marcar_com_o_mouse(vista);
        if arrasta && resposta.dragged() {
            self.rolar_com_selecao(ui, vista, area, pos, tempo.min(0.1), so_linhas);
        }
    }

    fn abrir_menu(&mut self, ui: &egui::Ui, vista: &Vista, area: &Area, pos: egui::Pos2) {
        let abaixo = area.corpo.top() + FOLGA + vista.linhas.len() as f32 * ALTURA_DA_LINHA;
        let recortes = self.recortes.as_ref().filter(|_| pos.y < abaixo);
        let lugar = recortes.and_then(|r| area.lugar(ui, r, pos));
        self.menu = lugar.map(|l| LinhaDoMenu {
            versao: vista.versao,
            ponto: Ponto {
                linha: vista.linhas[l.linha].offset,
                caractere: 0,
            },
        });
        if let Some(m) = &self.menu {
            self.leitura
                .pedir(Pedido::LerCabecalho(m.ponto.linha, m.versao));
        }
    }

    fn menu_da_linha(&self, ui: &mut egui::Ui, vista: &Vista) -> Option<DoMenu> {
        let Some(menu) = self.menu.as_ref().filter(|m| m.versao == vista.versao) else {
            ui.close();
            return None;
        };
        let mut acao = None;
        let escreve = self.escrevendo(vista);
        if escreve {
            let ha = self.ha_selecao();
            for (nome, ativo, a) in [
                ("Recortar", ha, DoMenu::Recortar),
                ("Copiar", ha, DoMenu::Copiar),
                ("Colar", true, DoMenu::Colar),
            ] {
                if ui.add_enabled(ativo, Button::new(nome)).clicked() {
                    acao = Some(a);
                    ui.close();
                }
            }
        }
        let item = |ui: &mut egui::Ui, texto: String, pedido: Pedido| {
            if ui.button(texto).clicked() {
                self.leitura.pedir(pedido);
                ui.close();
            }
        };
        let selecionado = self.selecao.as_ref().and_then(Selecao::faixa);
        let copiar = if selecionado.is_some() {
            "Copiar"
        } else {
            "Copiar linha"
        };
        let faixa = selecionado.unwrap_or(Faixa {
            de: menu.ponto,
            ate: menu.ponto,
            linhas_inteiras: true,
        });
        if !escreve {
            item(ui, copiar.into(), Pedido::Copiar(faixa, menu.versao));
        }
        ui.separator();
        let lido = self.leitura.tela().cabecalho;
        let desta = |pos, versao| (pos, versao) == (menu.ponto.linha, menu.versao);
        let Some((.., cabecalho)) = lido.filter(|(pos, versao, _)| desta(*pos, *versao)) else {
            ui.weak("Lendo a linha…");
            return acao;
        };
        let Some(cabecalho) = cabecalho else {
            ui.weak("Esta linha não tem data nem campos.");
            return acao;
        };
        if let Some(campos) = cabecalho.campos {
            // A thread primeiro: é o que mais se procura.
            for i in [1, 0, 2] {
                let este = ["este PID", "esta thread", "esta sessão"][i];
                let valor = &campos[i];
                let texto = format!("Filtrar por {este} ({valor})");
                item(ui, texto, Pedido::Campo(i, valor.clone()));
            }
            ui.separator();
        }
        let t = cabecalho.instante;
        item(
            ui,
            "Período: começar nesta linha".into(),
            Pedido::ComecarEm(t),
        );
        item(
            ui,
            "Período: terminar nesta linha".into(),
            Pedido::TerminarEm(t),
        );
        acao
    }

    /// O texto não pode sair de baixo de quem está selecionando.
    fn pausar_com_selecao(&self, vista: &Vista) {
        let selecionou = self.selecao.as_ref().is_some_and(|s| s.faixa().is_some());
        if selecionou && vista.ao_vivo == AoVivo::Ligado {
            self.leitura.pedir(Pedido::PausarAoVivo);
        }
    }

    fn rolar_com_selecao(
        &mut self,
        ui: &egui::Ui,
        vista: &Arc<Vista>,
        area: &Area,
        pos: egui::Pos2,
        tempo: f32,
        so_linhas: bool,
    ) {
        let [minimo, por_pixel, maximo] = ROLAGEM;
        // Negativo antes do começo, positivo depois do fim e zero no meio.
        let andar = |p: f32, de: f32, ate: f32| {
            let fora = p - p.clamp(de, ate);
            if fora == 0.0 {
                0.0
            } else {
                fora.signum() * (minimo + fora.abs() * por_pixel).min(maximo) * tempo
            }
        };
        let dy = andar(pos.y, area.corpo.top(), area.corpo.bottom());
        let dx = if so_linhas {
            0.0
        } else {
            andar(pos.x, area.texto.left(), area.texto.right())
        };
        if dx == 0.0 && dy == 0.0 {
            self.resto_da_selecao = 0.0;
            return;
        }
        // Sem novos movimentos do mouse, ninguém mais pediria um quadro.
        ui.ctx().request_repaint();
        if dx != 0.0 {
            let colunas = if dx < 0.0 {
                dx.floor().min(-1.0)
            } else {
                dx.ceil().max(1.0)
            };
            self.coluna = self.coluna.saturating_add_signed(colunas as isize);
        }
        let limite = TELAS_ACUMULADAS * self.visiveis as f32;
        self.resto_da_selecao = (self.resto_da_selecao + dy).clamp(-limite, limite);
        // Um pedido por vez: com o disco lento, a tela continuaria rolando depois de soltar.
        let esperando = self.rolou_com.as_ref();
        let esperando = esperando.is_some_and(|v| Arc::ptr_eq(v, vista));
        let linhas = self.resto_da_selecao.trunc();
        if linhas != 0.0 && !esperando {
            self.resto_da_selecao -= linhas;
            self.rolou_com = Some(vista.clone());
            self.navegar(Nav::Rows(linhas as i64));
        }
    }

    pub(super) fn ha_selecao(&self) -> bool {
        self.selecao.as_ref().is_some_and(|s| s.faixa().is_some())
    }

    pub(super) fn selecionar_tudo(&mut self) {
        if self.escreve_agora() {
            self.mandar(Comando::SelecionarTudo);
        } else if let Some(v) = self.leitura.tela().vista {
            self.selecao = Some(Selecao::tudo(&v));
            self.pausar_com_selecao(&v);
        }
    }

    pub(super) fn copiar(&mut self) {
        if self.escreve_agora() {
            self.mandar(Comando::Copiar);
            return;
        }
        let faixa = self.selecao.as_ref().and_then(Selecao::faixa);
        if let Some((faixa, v)) = faixa.zip(self.leitura.tela().vista) {
            self.leitura.pedir(Pedido::Copiar(faixa, v.versao));
        }
    }

    /// Só é chamado quando nenhum campo de texto está em uso.
    pub(super) fn atalhos_da_selecao(&mut self, ctx: &egui::Context, vista: &Vista) {
        let (tudo, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::CTRL, Key::A),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if tudo {
            self.selecao = Some(Selecao::tudo(vista));
            self.pausar_com_selecao(vista);
        }
        if esc {
            if vista.copiando.is_some() {
                self.leitura.pedir(Pedido::CancelarCopia);
            } else {
                self.selecao = None;
            }
        }
        // Um texto da barra, como o caminho do arquivo, também pode estar selecionado.
        let de_um_rotulo = ctx.plugin::<LabelSelectionState>().lock().has_selection();
        let copiar = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        let faixa = self.selecao.as_ref().and_then(Selecao::faixa);
        if let Some(faixa) = faixa.filter(|_| copiar && !de_um_rotulo) {
            self.leitura.pedir(Pedido::Copiar(faixa, vista.versao));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palavras() {
        let texto = "erro em banco_1: falha";
        assert_eq!(palavra(texto, 0), 0..4);
        assert_eq!(palavra(texto, 4), 4..5);
        assert_eq!(palavra(texto, 10), 8..15);
        assert_eq!(palavra(texto, 15), 15..16);
        assert_eq!(palavra(texto, 21), 17..22);
        assert_eq!(palavra(texto, 22), 22..22);
        assert_eq!(palavra("--", 1), 1..2);
        assert_eq!(palavra("", 0), 0..0);
        assert_eq!(palavra("  ação", 3), 2..6);
    }

    #[test]
    fn colunas_e_caracteres() {
        // A tabulação vai da coluna 1 à 4.
        let texto = "a\tbç";
        for (n, coluna) in [0, 1, 4, 5, 6].into_iter().enumerate() {
            assert_eq!(coluna_do_caractere(texto, n), coluna);
            assert_eq!(caractere_na_coluna(texto, coluna), n);
        }
        assert_eq!(caractere_na_coluna(texto, 2), 1);
        assert_eq!(caractere_na_coluna(texto, 3), 2);
        assert_eq!(caractere_na_coluna(texto, usize::MAX), 4);
    }
}
