//! Janela: barra superior, linhas, barras de rolagem, status, diálogos e atalhos.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::text::{CCursor, LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Key, Layout, Modifiers, Rect, RichText, Sense,
    Stroke, TextWrapMode, pos2, vec2,
};
use rustnotes_core::diagnostico;
use rustnotes_core::encoding::TextEncoding;
use rustnotes_core::pacote::{AndamentoDaExtracao, AndamentoDaPassagem, tamanho_legivel};
use rustnotes_core::tarefas::{Andamento, Leitura as Lido};

use crate::extrair::Gravacao;
use crate::grafico;
use crate::leitura::{
    AoVivo, Leitura, Oferta, Pedido, Pergunta, Tela, Vista, VistaDoPacote, milhar, porcento,
};
use crate::viewer::Nav;

mod abas;
mod edicao;
mod extrair;
mod favoritos;
mod lateral;
mod lista;
mod menu;
mod selecao;
pub mod tema;

pub use abas::Janela;
use favoritos::Painel;
use lateral::{Campo, Grupo};
pub(crate) use selecao::{caractere_na_coluna, coluna_do_caractere};

const ALTURA_DA_LINHA: f32 = 18.0;
/// Espaço entre a barra superior e a primeira linha.
const FOLGA: f32 = 4.0;
const LARGURA_DA_BARRA: f32 = 14.0;
const TAMANHO_DA_PEGA: f32 = 32.0;
const COLUNAS_POR_TAB: usize = 4;
/// Abaixo disto, a barra superior encurta o que mostra.
const JANELA_ESTREITA: f32 = 760.0;
const FUNDO_DO_DESTAQUE: Color32 = Color32::from_rgb(255, 214, 80);
const NUMERAR: &str = "Numerar linhas";
const LER_ATE_O_FIM: &str = "Ler até o fim";

const CODIFICACOES: [TextEncoding; 4] = [
    TextEncoding::Utf8,
    TextEncoding::Utf16Le,
    TextEncoding::Utf16Be,
    TextEncoding::Windows1252,
];

fn nome_da_codificacao(enc: TextEncoding) -> &'static str {
    match enc {
        TextEncoding::Utf8 => "UTF-8",
        TextEncoding::Utf16Le => "UTF-16 LE",
        TextEncoding::Utf16Be => "UTF-16 BE",
        TextEncoding::Windows1252 => "Windows-1252",
    }
}

/// O que falta descompactar antes de o arquivo escolhido começar a aparecer.
fn antes_do_texto(e: &AndamentoDaExtracao) -> Option<String> {
    if e.na_fila {
        return Some("Esperando outra descompactação terminar.".into());
    }
    let falta = e.anteriores > 0 && e.feito_dos_anteriores < 1.0;
    falta.then(|| {
        format!(
            "Descompactando antes os arquivos anteriores do pacote ({}): {}%",
            tamanho_legivel(e.anteriores),
            porcento(e.feito_dos_anteriores)
        )
    })
}

/// Como `3.456 linhas filtradas, 63% examinado`.
fn contagem(a: &Andamento, o_que: &str) -> String {
    let s = if a.total == 1 { "" } else { "s" };
    let total = milhar(a.total);
    let feito = porcento(a.progresso);
    match &a.erro {
        Some(e) => format!("{total} linha{s} {o_que}{s}, interrompido em {feito}%: {e}"),
        None if a.terminou => format!("{total} linha{s} {o_que}{s}"),
        None => format!("{total} linha{s} {o_que}{s}, {feito}% examinado"),
    }
}

/// O que a pessoa precisa saber sobre o que o período leu do arquivo.
fn aviso_do_periodo(v: &Vista) -> Option<&'static str> {
    v.periodo.em_uso.as_ref()?;
    let f = v.filtro.as_ref()?;
    let ao_vivo = v.ao_vivo != AoVivo::Desligado;
    match f.leitura {
        // Ao vivo, é por isso que as linhas novas não aparecem.
        Lido::SoOPeriodo | Lido::Tudo if ao_vivo && f.acaba_antes => {
            Some("O período termina antes do fim do log.")
        }
        Lido::SoOPeriodo => Some("Só o trecho do período foi lido."),
        Lido::Desordem if f.terminou => {
            Some("As datas deste log não estão em ordem. O arquivo inteiro foi lido.")
        }
        Lido::Desordem => Some("As datas deste log não estão em ordem. Lendo o arquivo inteiro."),
        Lido::FusoMuda => Some("O fuso muda neste arquivo. O período segue a hora escrita."),
        Lido::Procurando | Lido::Tudo => None,
    }
}

/// Colunas `[inicio, inicio + n)` da linha, com tabulações expandidas, e os trechos destacados.
///
/// `destaques` são posições em `texto`, em ordem; os devolvidos são posições no recorte.
fn recorte(
    texto: &str,
    inicio: usize,
    n: usize,
    destaques: &[Range<usize>],
) -> (String, Vec<Range<usize>>) {
    let mut saida = String::new();
    let mut trechos: Vec<Range<usize>> = Vec::new();
    let mut destaques = destaques.iter().peekable();
    let mut coluna = 0;
    for (pos, c) in texto.char_indices() {
        if coluna >= inicio + n {
            break;
        }
        while destaques.next_if(|d| d.end <= pos).is_some() {}
        let antes = saida.len();
        let largura = largura_em(coluna, c);
        let visivel = if c == '\t' { ' ' } else { c };
        for i in coluna..coluna + largura {
            if i >= inicio && i < inicio + n {
                saida.push(visivel);
            }
        }
        if saida.len() > antes && destaques.peek().is_some_and(|d| d.start <= pos) {
            match trechos.last_mut() {
                Some(t) if t.end == antes => t.end = saida.len(),
                _ => trechos.push(antes..saida.len()),
            }
        }
        coluna += largura;
    }
    (saida, trechos)
}

fn largura_em(coluna: usize, c: char) -> usize {
    if c == '\t' {
        COLUNAS_POR_TAB - coluna % COLUNAS_POR_TAB
    } else {
        1
    }
}

fn colunas(texto: &str) -> usize {
    texto.chars().fold(0, |col, c| col + largura_em(col, c))
}

/// Linhas já recortadas para a largura da janela. Evita refazer o recorte a cada quadro.
struct Recortes {
    vista: Arc<Vista>,
    coluna: usize,
    largura: usize,
    linhas: Vec<(String, Vec<Range<usize>>)>,
    /// Colunas da linha mais longa na tela.
    maior: usize,
}

impl Recortes {
    fn novo(vista: &Arc<Vista>, coluna: usize, largura: usize) -> Self {
        let linhas = vista.linhas.iter().zip(&vista.destaques);
        Self {
            vista: vista.clone(),
            coluna,
            largura,
            linhas: linhas
                .clone()
                .map(|(l, d)| recorte(&l.text, coluna, largura, d))
                .collect(),
            maior: linhas.map(|(l, _)| colunas(&l.text)).max().unwrap_or(0),
        }
    }

    fn serve(&self, vista: &Arc<Vista>, coluna: usize, largura: usize) -> bool {
        Arc::ptr_eq(&self.vista, vista) && self.coluna == coluna && self.largura == largura
    }
}

/// Opção `--medir`: mostra no terminal o tempo até as primeiras linhas e o custo dos quadros.
pub struct Medidor {
    inicio: Instant,
    exibiu: bool,
    quadros: Vec<f32>,
}

impl Medidor {
    pub fn novo(inicio: Instant) -> Self {
        Self {
            inicio,
            exibiu: false,
            quadros: Vec::new(),
        }
    }

    fn quadro(&mut self, trabalho: Option<f32>, com_linhas: bool) {
        self.quadros.extend(trabalho.map(|s| s * 1000.0));
        if com_linhas && !self.exibiu {
            self.exibiu = true;
            let ms = self.inicio.elapsed().as_secs_f64() * 1000.0;
            println!("primeiras linhas: {ms:.0} ms");
        }
    }
}

impl Drop for Medidor {
    fn drop(&mut self) {
        self.quadros.sort_by(f32::total_cmp);
        let n = self.quadros.len();
        if let Some(maior) = self.quadros.last() {
            let p95 = self.quadros[(n * 95).div_ceil(100) - 1];
            println!("quadros: {n} | trabalho p95: {p95:.2} ms | max: {maior:.2} ms");
        }
    }
}

/// Um arquivo aberto, ou uma aba vazia.
struct Aba {
    id: u64,
    /// O último que foi pedido.
    caminho: Option<PathBuf>,
    leitura: Leitura,
    oculta: bool,
    /// O que a janela precisa fazer depois deste quadro.
    quer_fechar: bool,
    /// O nome do log de hoje, se este é o de ontem.
    virada: Option<String>,
    /// Abrir o de hoje, ou só fechar o aviso.
    quer_virada: Option<bool>,
    /// O teclado é do menu neste quadro.
    com_menu: bool,
    para_a_janela: Vec<extrair::ParaAJanela>,
    visiveis: usize,
    resto_da_roda: f32,
    coluna: usize,
    ir_para: Option<String>,
    /// A barra da busca e do filtro está aberta. Ao trocar de aba, continua como estava.
    lateral: bool,
    busca: Campo,
    filtro: Campo,
    periodo: Grupo<2>,
    /// PID, thread e sessão.
    campos: Grupo<3>,
    /// A linha do menu do botão direito.
    menu: Option<selecao::LinhaDoMenu>,
    /// Atalho que espera os campos receberem o texto digitado no mesmo quadro.
    ao_desenhar: Option<Pedido>,
    /// O arquivo a que os campos se referem.
    geracao: u64,
    /// Última linha encontrada para a qual a tela já foi rolada na horizontal.
    atual: Option<u64>,
    /// Última contagem conhecida, usada enquanto a nova não fica pronta.
    linhas_novas: u64,
    recortes: Option<Recortes>,
    selecao: Option<selecao::Selecao>,
    edicao: edicao::NaTela,
    /// Fração de linha que falta rolar ao arrastar para fora da borda.
    resto_da_selecao: f32,
    /// A tela em que a última dessas rolagens foi pedida.
    rolou_com: Option<Arc<Vista>>,
    titulo: Option<String>,
    /// A lista de um pacote, no lugar do texto.
    escolha: Option<lista::Escolha>,
}

/// Para o diagnóstico: quadros de cada segundo e o mais demorado deles.
struct Ritmo {
    desde: Instant,
    quadros: u64,
    pior: Duration,
}

impl Ritmo {
    fn novo() -> Self {
        Self {
            desde: Instant::now(),
            quadros: 0,
            pior: Duration::ZERO,
        }
    }

    fn quadro(&mut self, trabalho: Option<f32>) {
        self.quadros += 1;
        let trabalho = Duration::try_from_secs_f32(trabalho.unwrap_or(0.0));
        self.pior = self.pior.max(trabalho.unwrap_or_default());
        if self.desde.elapsed() >= Duration::from_secs(1) {
            diagnostico::anotar("quadros", self.quadros, Duration::ZERO, self.pior);
            *self = Self::novo();
        }
    }
}

impl Aba {
    fn nova(id: u64, leitura: Leitura) -> Self {
        Self {
            id,
            caminho: None,
            leitura,
            oculta: false,
            quer_fechar: false,
            virada: None,
            quer_virada: None,
            com_menu: false,
            para_a_janela: Vec::new(),
            visiveis: 0,
            resto_da_roda: 0.0,
            coluna: 0,
            ir_para: None,
            lateral: false,
            busca: Campo::novo("busca", id),
            filtro: Campo::novo("filtro", id),
            periodo: Grupo::novo(["de", "ate"], id),
            campos: Grupo::novo(["pid", "thread", "sessao"], id),
            menu: None,
            ao_desenhar: None,
            geracao: 0,
            atual: None,
            linhas_novas: 0,
            recortes: None,
            selecao: None,
            edicao: edicao::NaTela::default(),
            resto_da_selecao: 0.0,
            rolou_com: None,
            titulo: None,
            escolha: None,
        }
    }

    fn abrir(&mut self, caminho: PathBuf) {
        self.leitura.pedir(Pedido::Abrir(caminho.clone()));
        self.caminho = Some(caminho);
    }

    /// Pode receber um arquivo sem tirar outro da tela.
    fn livre(&self) -> bool {
        self.caminho.is_none() && self.leitura.tela().vazia()
    }

    fn ocultar(&mut self, sim: bool) {
        if self.oculta != sim {
            self.oculta = sim;
            self.leitura.pedir(Pedido::Ocultar(sim));
        }
    }

    fn nome(&self, tela: &Tela) -> String {
        let do_caminho = || {
            let nome = self.caminho.as_ref()?.file_name()?;
            Some(nome.to_string_lossy().into_owned())
        };
        let nome = nome(tela).or_else(do_caminho);
        nome.unwrap_or_else(|| "Nova aba".into())
    }

    fn titulo_da_janela(&self, tela: &Tela) -> String {
        if self.caminho.is_none() && tela.vazia() {
            return "RustNotes".into();
        }
        let sinal = if self.modificado() { "● " } else { "" };
        format!("{sinal}RustNotes - {}", self.nome(tela))
    }

    fn navegar(&self, nav: Nav) {
        self.leitura.pedir(Pedido::Navegar(nav));
    }

    fn atalhos(&mut self, ctx: &egui::Context, aberto: bool) {
        if self.com_menu {
            return;
        }
        let ir_para = ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::G));
        if ir_para && aberto {
            self.ir_para = Some(String::new());
        }
        if !aberto || self.ir_para.is_some() {
            return;
        }
        self.atalhos_da_busca(ctx);
        self.atalhos_da_edicao(ctx);
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            self.recarregar();
        }
        let indo = self.leitura.tela().vista.is_some_and(|v| {
            let pacote = v.pacote.as_ref();
            pacote.is_some_and(|p| p.indo_ao_fim)
        });
        if indo && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.leitura.pedir(Pedido::CancelarIda);
        }
        if ctx.egui_wants_keyboard_input() || self.escreve_agora() {
            return;
        }
        if let Some(v) = self.leitura.tela().vista {
            self.atalhos_da_selecao(ctx, &v);
        }
        let (navs, colunas) = ctx.input_mut(|i| {
            let inicio = i.consume_key(Modifiers::CTRL, Key::Home);
            let fim = i.consume_key(Modifiers::CTRL, Key::End);
            let vezes = |k: Key| i.num_presses(k) as i64;
            let mut navs = Vec::new();
            let linhas = vezes(Key::ArrowDown) - vezes(Key::ArrowUp);
            if linhas != 0 {
                navs.push(Nav::Rows(linhas));
            }
            navs.extend((0..vezes(Key::PageDown)).map(|_| Nav::PageDown));
            navs.extend((0..vezes(Key::PageUp)).map(|_| Nav::PageUp));
            if inicio {
                navs.push(Nav::Start);
            }
            if fim {
                navs.push(Nav::End);
            }
            (navs, vezes(Key::ArrowRight) - vezes(Key::ArrowLeft))
        });
        for nav in navs {
            self.navegar(nav);
        }
        self.coluna = self.coluna.saturating_add_signed(colunas as isize * 4);
    }

    /// Desligado ou pausado, liga; ligado, desliga.
    fn alternar_ao_vivo(&self) {
        let estado = self.leitura.tela().vista.map(|v| v.ao_vivo);
        let ligar = estado != Some(AoVivo::Ligado);
        self.leitura.pedir(Pedido::AoVivo(ligar));
    }

    fn ao_vivo(&mut self, ui: &mut egui::Ui, v: &Vista) {
        let c = tema::cores(ui);
        let (texto, cor, dica) = match v.ao_vivo {
            AoVivo::Desligado => ("○ Ao vivo", c.texto, "Acompanhar o fim do arquivo"),
            AoVivo::Ligado => ("● Ao vivo", c.ao_vivo, "Parar de acompanhar"),
            AoVivo::Pausado => ("● Ao vivo pausado", c.pausado, "Retomar e ir ao fim"),
        };
        let mut botao = Button::new(RichText::new(texto).color(cor));
        if v.ao_vivo != AoVivo::Desligado {
            botao = botao.stroke(Stroke::new(1.0, cor));
        }
        let botao = ui.add(botao).on_hover_text(format!("{dica} (Ctrl+L)"));
        if botao.clicked() {
            self.alternar_ao_vivo();
        }
        if v.ha_novo {
            let novo = ui
                .button("Há conteúdo novo")
                .on_hover_text("Mostrar o que chegou ao arquivo, sem sair do lugar");
            if novo.clicked() {
                self.leitura.pedir(Pedido::MostrarNovo);
            }
        } else if v.confirmando {
            ui.weak("Conferindo se há mais…").on_hover_text(
                "O Windows guarda por alguns segundos o tamanho de um arquivo da rede. Se houver \
                 mais, aparece sozinho.",
            );
        }
        self.linhas_novas = v.linhas_novas.unwrap_or(self.linhas_novas);
        let aviso = match self.linhas_novas {
            0 if v.linhas_novas.is_none() => "Linhas novas".into(),
            0 => return,
            1 => "1 linha nova".into(),
            n => format!("{} linhas novas", milhar(n)),
        };
        let aviso = ui.button(aviso).on_hover_text("Ir ao fim, sem retomar");
        if aviso.clicked() {
            self.navegar(Nav::End);
        }
    }

    /// O texto de um pacote não muda, então não há o que acompanhar ao vivo.
    fn do_pacote(&self, ui: &mut egui::Ui, p: &VistaDoPacote) {
        ui.weak("Somente leitura")
            .on_hover_text("O texto está em um pacote, que não é alterado.");
        if let Some(entrada) = &p.entrada {
            if ui.button("Arquivos do pacote").clicked() {
                self.leitura.pedir(Pedido::ListarPacote);
            }
            ui.strong(entrada);
        }
    }

    /// O que diz ou muda o estado do que está na tela. O resto fica no menu.
    fn barra_superior(&mut self, ui: &mut egui::Ui, v: &Vista) {
        let estreita = ui.available_width() < JANELA_ESTREITA;
        // O lado direito vem primeiro: em uma janela estreita, quem encolhe é o caminho.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !v.filtros.is_empty() {
                self.selo_do_filtro(ui, &v.filtros, if estreita { 6 } else { 24 });
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                self.lado_esquerdo(ui, v);
            });
        });
    }

    fn lado_esquerdo(&mut self, ui: &mut egui::Ui, v: &Vista) {
        match &v.pacote {
            Some(p) => self.do_pacote(ui, p),
            None if v.edicao.is_some() => self.editando(ui, v),
            None => self.ao_vivo(ui, v),
        }
        let caminho = v.caminho.display().to_string();
        let texto = RichText::new(&caminho).weak();
        ui.add(egui::Label::new(texto).truncate())
            .on_hover_text(caminho);
    }

    fn mensagens(&mut self, ui: &mut egui::Ui, tela: &Tela, vista: Option<&Vista>) {
        // Se nada abriu, o erro fica no meio da janela, com o que dá para fazer.
        let erro = tela.erro.as_deref().filter(|_| tela.nao_abriu().is_none());
        let aviso = tela.aviso.as_deref();
        let faixa = |ui: &mut egui::Ui, cor: Color32, texto: &str, botao: Option<&str>| {
            egui::Frame::new()
                .fill(cor)
                .inner_margin(6)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(Color32::WHITE, texto);
                        botao.is_some_and(|b| ui.button(b).clicked())
                    })
                    .inner
                })
                .inner
        };
        let (vermelho, azul) = (tema::FAIXA_DE_ERRO, tema::FAIXA_DE_AVISO);
        if let Some(nome) = &self.virada {
            let faixa = egui::Frame::new().fill(azul).inner_margin(6);
            faixa.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let texto = format!("O log de hoje já existe: {nome}");
                    ui.colored_label(Color32::WHITE, texto);
                    if ui.button("Abrir log de hoje").clicked() {
                        self.quer_virada = Some(true);
                    }
                    if ui.button("Fechar").clicked() {
                        self.quer_virada = Some(false);
                    }
                });
            });
        }
        if let Some(e) = erro
            && faixa(ui, vermelho, e, Some("Fechar"))
        {
            self.leitura.dispensar_mensagens();
        }
        if let Some(a) = aviso {
            let botao = match tela.oferta {
                Some(Oferta::Numerar) => NUMERAR,
                Some(Oferta::LerAteOFim) => LER_ATE_O_FIM,
                None => "Fechar",
            };
            if faixa(ui, azul, a, Some(botao)) {
                if tela.oferta.is_some() {
                    self.leitura.pedir(Pedido::ContinuarIndexacao);
                } else {
                    self.leitura.dispensar_mensagens();
                }
            }
        }
        if let Some(g) = tela.gravacao.as_deref().filter(|g| na_faixa(g, vista)) {
            self.mensagem_da_gravacao(ui, g);
        }
        self.mensagens_da_edicao(ui, tela);
        let Some(v) = vista else {
            return;
        };
        let mudou = if v.edicao.is_some() {
            "O arquivo do disco foi trocado ou reescrito por outro programa. O que você escreveu \
             continua aqui: copie o texto ou use Arquivo → Salvar como."
        } else {
            "O arquivo mudou no disco."
        };
        if v.mudou && faixa(ui, vermelho, mudou, Some("Recarregar")) {
            self.recarregar();
        }
        let Some(p) = &v.pacote else {
            return;
        };
        if let Some(d) = &p.dano {
            let texto = format!("Atenção: {d}. A tela mostra o que foi possível ler.");
            faixa(ui, vermelho, &texto, None);
        }
        if !p.parece_texto {
            faixa(ui, azul, "Este arquivo não parece ser um texto.", None);
        }
        if p.indo_ao_fim && tela.oferta.is_none() {
            let feito = porcento(p.passagem.as_ref().map_or(1.0, |a| a.progresso));
            let texto = format!("Lendo o pacote para ir ao fim: {feito}%");
            if faixa(ui, azul, &texto, Some("Cancelar")) {
                self.leitura.pedir(Pedido::CancelarIda);
            }
        }
    }

    fn status(&self, ui: &mut egui::Ui, v: &Vista) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().button_padding.y = 1.0;
            if v.edicao.is_some() {
                ui.label(nome_da_codificacao(v.codificacao))
                    .on_hover_text("Termine a edição para trocar a codificação.");
            } else {
                self.menu_da_codificacao(ui, v);
            }
            ui.weak(tamanho_legivel(v.tamanho));
            if grafico::pela_cpu(ui.ctx()) {
                let dica = "A janela é desenhada pela CPU, porque o OpenGL 2.0 não está disponível \
                            ou porque isso foi pedido ao abrir o programa.";
                ui.weak("CPU").on_hover_text(dica);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                self.situacao(ui, v);
            });
        });
    }

    fn menu_da_codificacao(&self, ui: &mut egui::Ui, v: &Vista) {
        ui.menu_button(nome_da_codificacao(v.codificacao), |ui| {
            for enc in CODIFICACOES {
                let atual = enc == v.codificacao;
                let clicou = ui
                    .selectable_label(atual, nome_da_codificacao(enc))
                    .clicked();
                if clicou && !atual {
                    self.leitura.pedir(Pedido::Codificacao(enc));
                }
                if clicou {
                    ui.close();
                }
            }
        });
    }

    /// O que está sendo feito e quantas linhas há.
    fn situacao(&self, ui: &mut egui::Ui, v: &Vista) {
        let (total, terminou) = v.total;
        let passagem = v.pacote.as_ref().and_then(|p| p.passagem.as_ref());
        let sem_numeros = v.rede && v.parada && total == 0 && !terminou && passagem.is_none();
        self.contagens(ui, v, passagem.is_some(), sem_numeros);
        if let Some(feito) = v.copiando {
            ui.separator();
            ui.label(format!("Copiando: {}%", porcento(feito)));
            if ui.small_button("Cancelar").on_hover_text("Esc").clicked() {
                self.leitura.pedir(Pedido::CancelarCopia);
            }
        }
        self.andamento_da_gravacao(ui);
        self.andamento_do_salvar(ui);
        if let Some(b) = v.busca.as_ref().filter(|_| !self.lateral) {
            ui.separator();
            ui.label(contagem(b, "encontrada"));
        }
        if v.procurando {
            ui.separator();
            ui.label("Procurando…");
        }
        if diagnostico::ativo() {
            ui.separator();
            ui.label("Gravando diagnóstico");
        }
        if terminou && passagem.is_none() {
            return;
        }
        ui.separator();
        if let Some(p) = passagem {
            self.status_da_passagem(ui, v, p);
            return;
        }
        if sem_numeros {
            let dica =
                "Lê o arquivo inteiro pela rede e pode demorar. Dá para rolar enquanto isso.";
            if ui.small_button(NUMERAR).on_hover_text(dica).clicked() {
                self.leitura.pedir(Pedido::ContinuarIndexacao);
            }
            return;
        }
        let feito = porcento(v.progresso);
        if let Some(e) = &v.erro_do_indice {
            ui.label(format!("Indexação interrompida em {feito}%: {e}"));
        } else if v.parada {
            ui.label(format!("Indexação parada em {feito}%"));
            if ui.small_button("Continuar").clicked() {
                self.leitura.pedir(Pedido::ContinuarIndexacao);
            }
        } else {
            ui.label(format!("Indexando: {feito}%"));
            if ui.small_button("Parar").clicked() {
                self.leitura.pedir(Pedido::PararIndexacao);
            }
        }
    }

    /// Quantas linhas há e, com filtro, quantas aparecem.
    fn contagens(&self, ui: &mut egui::Ui, v: &Vista, no_pacote: bool, sem_numeros: bool) {
        let (total, terminou) = v.total;
        let ate_agora = if terminou { "" } else { " até agora" };
        if let Some(f) = &v.filtro {
            let juntas = f.terminou && f.erro.is_none() && total > 0;
            let texto = if juntas {
                format!("{} de {} linhas{ate_agora}", milhar(f.total), milhar(total))
            } else {
                contagem(f, "filtrada")
            };
            ui.colored_label(tema::cores(ui).filtro, texto);
            if let Some(aviso) = aviso_do_periodo(v) {
                ui.separator();
                ui.label(aviso);
                self.examinar_tudo(ui, f);
            }
            if juntas {
                return;
            }
            ui.separator();
        }
        if sem_numeros {
            ui.label("Arquivo na rede, linhas não numeradas");
        } else if !no_pacote || total > 1 {
            // Pela rede, um arquivo no meio de um pacote ainda não tem as linhas numeradas.
            let plural = if total == 1 { "linha" } else { "linhas" };
            ui.label(format!("{} {plural}{ate_agora}", milhar(total)));
        }
    }

    /// O botão só aparece se o período dispensou uma parte do arquivo.
    fn examinar_tudo(&self, ui: &mut egui::Ui, f: &Andamento) {
        if f.leitura != Lido::SoOPeriodo {
            return;
        }
        let dica = "Lê o arquivo inteiro, para o caso de haver linhas do período fora do lugar.";
        let botao = ui.small_button("Examinar tudo").on_hover_text(dica);
        if botao.clicked() {
            self.leitura.pedir(Pedido::ExaminarTudo);
        }
    }

    /// Enquanto o pacote não foi lido até o fim.
    fn status_da_passagem(&self, ui: &mut egui::Ui, v: &Vista, p: &AndamentoDaPassagem) {
        let feito = porcento(p.progresso);
        let (texto, botao, pedido) = match &p.erro {
            Some(e) if p.extracao.is_some() => (
                format!("Descompactação interrompida em {feito}%: {e}"),
                "Continuar",
                Pedido::ContinuarIndexacao,
            ),
            Some(e) => (
                format!("Leitura do pacote interrompida em {feito}%: {e}"),
                "Continuar",
                Pedido::ContinuarIndexacao,
            ),
            None if p.extracao.is_some() => {
                self.status_da_extracao(ui, p);
                return;
            }
            None if !v.parada => (
                format!("Lendo o pacote: {feito}%"),
                "Parar",
                Pedido::PararIndexacao,
            ),
            None if v.rede => (
                format!("Pacote na rede, lido até {feito}%"),
                LER_ATE_O_FIM,
                Pedido::ContinuarIndexacao,
            ),
            None => (
                format!("Leitura do pacote parada em {feito}%"),
                "Continuar",
                Pedido::ContinuarIndexacao,
            ),
        };
        ui.label(texto);
        if ui.small_button(botao).clicked() {
            self.leitura.pedir(pedido);
        }
        if p.extracao.is_some() {
            self.cancelar_extracao(ui);
        }
    }

    fn status_da_extracao(&self, ui: &mut egui::Ui, p: &AndamentoDaPassagem) {
        let Some(e) = &p.extracao else {
            return;
        };
        ui.label(antes_do_texto(e).unwrap_or_else(|| {
            let feito = porcento(p.progresso);
            format!("Descompactando: {feito}% de {}", tamanho_legivel(e.tamanho))
        }));
        self.cancelar_extracao(ui);
    }

    fn cancelar_extracao(&self, ui: &mut egui::Ui) {
        let botao = ui.small_button("Cancelar descompactação");
        let dica = "Fecha este texto e apaga o arquivo temporário.";
        if botao.on_hover_text(dica).clicked() {
            self.leitura.pedir(Pedido::CancelarDescompactacao);
        }
    }

    /// Uma extração que ocupa muita memória ou baixa o pacote pela rede.
    fn dialogo_de_extracao(&self, ctx: &egui::Context, p: &Pergunta) {
        let q = &p.preparo;
        let mut linhas = vec![format!(
            "O arquivo tem {} e vai para um temporário, apagado ao fechar. Há {} livres no disco.",
            tamanho_legivel(q.tamanho),
            tamanho_legivel(q.livre)
        )];
        if q.anteriores > 0 {
            linhas.push(format!(
                "Antes dele, é preciso descompactar {} de outros arquivos do pacote.",
                tamanho_legivel(q.anteriores)
            ));
        }
        linhas.push(format!(
            "A descompactação vai usar {} de memória.",
            tamanho_legivel(q.memoria)
        ));
        if q.rede {
            linhas.push("O pacote está na rede e será baixado, o que pode demorar.".into());
        }
        let mut resposta = None;
        egui::Window::new("Descompactar para abrir?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 80.0))
            .show(ctx, |ui| {
                ui.strong(&p.nome);
                for l in linhas {
                    ui.label(l);
                }
                ui.horizontal(|ui| {
                    if ui.button("Descompactar").clicked() {
                        resposta = Some(Pedido::Descompactar);
                    }
                    if ui.button("Cancelar").clicked() {
                        resposta = Some(Pedido::NaoDescompactar);
                    }
                });
            });
        if let Some(r) = resposta {
            self.leitura.pedir(r);
        }
    }

    /// Antes de a lista usar as mesmas teclas.
    fn teclas_da_extracao(&self, ctx: &egui::Context) {
        let (enter, esc) = ctx.input_mut(|i| {
            // A tecla que escolheu na lista pode continuar apertada.
            let nova = |e: &egui::Event| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            };
            let nova = i.events.iter().any(nova);
            let enter = i.consume_key(Modifiers::NONE, Key::Enter);
            (enter && nova, i.consume_key(Modifiers::NONE, Key::Escape))
        });
        if esc {
            self.leitura.pedir(Pedido::NaoDescompactar);
        } else if enter {
            self.leitura.pedir(Pedido::Descompactar);
        }
    }

    fn dialogo_ir_para(&mut self, ctx: &egui::Context) {
        let Some(texto) = &mut self.ir_para else {
            return;
        };
        let mut ir = false;
        let mut fechar = ctx.input(|i| i.key_pressed(Key::Escape));
        egui::Window::new("Ir para linha")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 80.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let campo = ui.add(egui::TextEdit::singleline(texto).desired_width(160.0));
                    ir = campo.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    campo.request_focus();
                    ir |= ui.button("Ir").clicked();
                    fechar |= ui.button("Cancelar").clicked();
                });
            });
        // Aceita o número como aparece na tela, com pontos.
        texto.retain(|c| c.is_ascii_digit());
        if ir && let Ok(n @ 1..) = texto.parse() {
            self.leitura.pedir(Pedido::IrParaLinha(n));
            fechar = true;
        }
        if fechar {
            self.ir_para = None;
        }
    }

    fn sem_texto(&mut self, ui: &mut egui::Ui, tela: &Tela) {
        let area = ui.max_rect();
        if let Some(erro) = tela.nao_abriu() {
            let meio = Rect::from_center_size(area.center(), vec2(area.width().min(620.0), 120.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(meio), |ui| {
                ui.vertical_centered(|ui| {
                    ui.colored_label(tema::cores(ui).erro, erro);
                    ui.add_space(8.0);
                    if let Some(c) = self.caminho.clone()
                        && ui.button("Tentar de novo").clicked()
                    {
                        self.abrir(c);
                    }
                    ui.add_space(4.0);
                    self.quer_fechar |= ui.button("Fechar").clicked();
                });
            });
            return;
        }
        let texto = if tela.abrindo {
            "Abrindo…"
        } else {
            "Abra um arquivo com Ctrl+O ou arraste-o para esta janela."
        };
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            texto,
            FontId::proportional(16.0),
            ui.visuals().weak_text_color(),
        );
    }

    fn linhas(&mut self, ui: &mut egui::Ui, vista: &Arc<Vista>) {
        let area = ui.max_rect();
        let canto = area.max - vec2(LARGURA_DA_BARRA, LARGURA_DA_BARRA);
        let corpo = Rect::from_min_max(area.min, canto);
        let visiveis = ((corpo.height() - FOLGA) / ALTURA_DA_LINHA)
            .floor()
            .max(1.0) as usize;
        if visiveis != self.visiveis {
            self.visiveis = visiveis;
            self.leitura.pedir(Pedido::Visiveis(visiveis));
        }
        let passagem = vista.pacote.as_ref().and_then(|p| p.passagem.as_ref());
        let extracao = passagem.and_then(|p| p.extracao.as_ref());
        if let Some(texto) = extracao.and_then(antes_do_texto) {
            ui.painter().text(
                area.center(),
                Align2::CENTER_CENTER,
                texto,
                FontId::proportional(16.0),
                ui.visuals().weak_text_color(),
            );
        }

        let fonte = FontId::monospace(14.0);
        let cor = ui.visuals().text_color();
        let fraca = ui.visuals().weak_text_color();
        let amostra = ui
            .painter()
            .layout_no_wrap("0".repeat(100), fonte.clone(), cor);
        let largura_do_caractere = (amostra.size().x / 100.0).max(1.0);

        let numeros: Vec<String> = vista
            .linhas
            .iter()
            .map(|l| match l.line {
                _ if l.continuation => "↳".into(),
                Some(n) => milhar(n + 1),
                None => "…".into(),
            })
            .collect();
        let digitos = numeros.iter().map(|n| n.chars().count()).max().unwrap_or(0);
        let margem = (digitos.max(7) as f32 + 2.0) * largura_do_caractere;
        let texto = Rect::from_min_max(pos2(corpo.left() + margem + 6.0, corpo.top()), corpo.max);
        let largura = (texto.width() / largura_do_caractere).ceil().max(1.0) as usize;

        self.roda_do_mouse(ui, corpo, largura_do_caractere);
        let maior = match &self.recortes {
            Some(r) if Arc::ptr_eq(&r.vista, vista) => r.maior,
            _ => Recortes::novo(vista, 0, 0).maior,
        };
        let coluna_maxima = (maior + 1).saturating_sub(largura);
        self.mostrar_destaque(vista, largura);
        self.rolar_ate_o_cursor(vista, largura);
        self.coluna = self.coluna.min(coluna_maxima);

        let trilho = Rect::from_min_max(
            pos2(corpo.right(), area.top()),
            pos2(area.right(), corpo.bottom()),
        );
        let fracao = vista.topo as f64 / vista.topo_do_fim.max(1) as f64;
        if let Some(f) = barra(ui, trilho, true, fracao, vista.topo_do_fim > 0) {
            self.navegar(Nav::Fraction(f));
        }
        let trilho = Rect::from_min_max(
            pos2(texto.left(), corpo.bottom()),
            pos2(corpo.right(), area.bottom()),
        );
        let fracao = self.coluna as f64 / coluna_maxima.max(1) as f64;
        if let Some(f) = barra(ui, trilho, false, fracao, coluna_maxima > 0) {
            self.coluna = (f * coluna_maxima as f64).round() as usize;
        }

        let coluna = self.coluna;
        if !self
            .recortes
            .as_ref()
            .is_some_and(|r| r.serve(vista, coluna, largura))
        {
            self.recortes = Some(Recortes::novo(vista, coluna, largura));
        }
        let area = selecao::Area {
            corpo,
            texto,
            fonte: fonte.clone(),
            largura_do_caractere,
        };
        self.mouse_na_selecao(ui, vista, &area);
        let Some(recortes) = &self.recortes else {
            return;
        };
        let marcados = self.selecao.as_ref().map(|s| s.marcados(&vista.linhas));
        let pintor = ui.painter().with_clip_rect(corpo);
        let fundo = tema::cores(ui).margem;
        pintor.rect_filled(corpo.with_max_x(corpo.left() + margem), 0.0, fundo);
        let pintor_do_texto = ui.painter().with_clip_rect(texto);
        if vista.linhas.is_empty() && vista.filtro.as_ref().is_some_and(|f| f.terminou) {
            let meio = corpo.center();
            let aviso = nenhuma_linha(vista);
            let fonte = FontId::proportional(16.0);
            pintor.text(meio, Align2::CENTER_CENTER, aviso, fonte, fraca);
        }
        for (i, (numero, (linha, trechos))) in numeros.into_iter().zip(&recortes.linhas).enumerate()
        {
            let y = corpo.top() + FOLGA + i as f32 * ALTURA_DA_LINHA;
            let x = corpo.left() + margem - largura_do_caractere;
            pintor.text(pos2(x, y), Align2::RIGHT_TOP, numero, fonte.clone(), fraca);
            let onde = pos2(texto.left(), y);
            if Some(vista.linhas[i].offset) == vista.atual {
                let faixa = Rect::from_min_size(onde, vec2(texto.width(), ALTURA_DA_LINHA));
                let cor = ui.visuals().selection.bg_fill.gamma_multiply(0.5);
                pintor_do_texto.rect_filled(faixa, 0.0, cor);
            }
            if let Some(m) = marcados.as_ref().and_then(|m| m[i].as_ref()) {
                let textos = (vista.linhas[i].text.as_str(), linha.as_str());
                area.pintar(ui, onde, textos, recortes.coluna, m);
            }
            if trechos.is_empty() {
                pintor_do_texto.text(onde, Align2::LEFT_TOP, linha, fonte.clone(), cor);
            } else {
                let destacada = destacada(linha, trechos, &fonte, cor);
                let desenho = pintor_do_texto.layout_job(destacada);
                pintor_do_texto.galley(onde, desenho, cor);
            }
        }
        self.desenhar_o_cursor(ui, vista, &area, recortes);
    }

    /// Ao chegar a uma linha encontrada, rola na horizontal se o trecho estiver fora da janela.
    fn mostrar_destaque(&mut self, vista: &Vista, largura: usize) {
        if vista.atual == self.atual {
            return;
        }
        let i = vista
            .linhas
            .iter()
            .position(|l| Some(l.offset) == vista.atual);
        if vista.atual.is_some() && i.is_none() {
            return; // a linha ainda não chegou à tela
        }
        self.atual = vista.atual;
        let Some(i) = i else {
            return;
        };
        if let Some(d) = vista.destaques[i].first() {
            let antes = colunas(&vista.linhas[i].text[..d.start]);
            let ate = antes + colunas(&vista.linhas[i].text[d.clone()]);
            if antes < self.coluna || ate > self.coluna + largura {
                self.coluna = antes.saturating_sub(largura / 4);
            }
        }
    }

    fn roda_do_mouse(&mut self, ui: &egui::Ui, corpo: Rect, largura_do_caractere: f32) {
        if self.ir_para.is_some() || !ui.rect_contains_pointer(corpo) {
            return;
        }
        let roda = ui.input(|i| i.smooth_scroll_delta());
        self.resto_da_roda -= roda.y / ALTURA_DA_LINHA;
        let linhas = self.resto_da_roda.trunc();
        self.resto_da_roda -= linhas;
        if linhas != 0.0 {
            self.navegar(Nav::Rows(linhas as i64));
        }
        let colunas = (-roda.x / largura_do_caractere).round() as isize;
        self.coluna = self.coluna.saturating_add_signed(colunas);
    }
}

fn nenhuma_linha(v: &Vista) -> String {
    let Some([de, ate]) = &v.periodo.log else {
        return "Nenhuma linha corresponde ao filtro.".into();
    };
    let o_que = if v.filtros.len() == 1 {
        "Nenhuma linha neste período."
    } else {
        "Nenhuma linha corresponde aos filtros."
    };
    format!("{o_que}\nO log vai de {de} a {ate}.")
}

fn destacada(linha: &str, trechos: &[Range<usize>], fonte: &FontId, cor: Color32) -> LayoutJob {
    let comum = TextFormat::simple(fonte.clone(), cor);
    let mut fundo = TextFormat::simple(fonte.clone(), Color32::BLACK);
    fundo.background = FUNDO_DO_DESTAQUE;
    let mut job = LayoutJob::default();
    let mut pos = 0;
    for t in trechos {
        job.append(&linha[pos..t.start], 0.0, comum.clone());
        job.append(&linha[t.clone()], 0.0, fundo.clone());
        pos = t.end;
    }
    job.append(&linha[pos..], 0.0, comum);
    job
}

/// Barra de rolagem própria. Devolve a fração escolhida enquanto é arrastada.
///
/// A posição é uma fração em `f64`, sem converter o arquivo em pixels: com milhões de linhas,
/// a rolagem pronta da biblioteca perderia precisão.
fn barra(ui: &egui::Ui, trilho: Rect, vertical: bool, fracao: f64, ativa: bool) -> Option<f64> {
    let (inicio, tamanho) = if vertical {
        (trilho.top(), trilho.height())
    } else {
        (trilho.left(), trilho.width())
    };
    let pega = TAMANHO_DA_PEGA.min(tamanho);
    let curso = f64::from((tamanho - pega).max(1.0));
    let visual = ui.visuals();
    ui.painter()
        .rect_filled(trilho, 0.0, visual.extreme_bg_color);
    if !ativa {
        return None;
    }
    let id = ui.scope_id().with(("barra", vertical));
    let resposta = ui.interact(trilho, id, Sense::click_and_drag());
    let nova = resposta.interact_pointer_pos().map(|p| {
        let p = if vertical { p.y } else { p.x };
        (f64::from(p - inicio - pega / 2.0) / curso).clamp(0.0, 1.0)
    });
    // Enquanto arrasta, a pega segue o mouse mesmo que as linhas ainda não tenham chegado.
    let desloca = (nova.unwrap_or(fracao).clamp(0.0, 1.0) * curso) as f32;
    let retangulo = if vertical {
        Rect::from_min_size(trilho.min + vec2(0.0, desloca), vec2(trilho.width(), pega))
    } else {
        Rect::from_min_size(trilho.min + vec2(desloca, 0.0), vec2(pega, trilho.height()))
    };
    let cor = visual.widgets.style(&resposta).fg_stroke.color;
    ui.painter()
        .rect_filled(retangulo.shrink(2.0), 4.0, cor.gamma_multiply(0.6));
    nova
}

/// Com um texto na tela, o andamento fica na barra de baixo.
fn na_faixa(g: &Gravacao, vista: Option<&Vista>) -> bool {
    vista.is_none() || !matches!(g, Gravacao::Andando { .. })
}

/// O painel das mensagens ocuparia espaço mesmo vazio.
fn ha_mensagens(tela: &Tela, vista: Option<&Vista>) -> bool {
    let do_pacote = |p: &VistaDoPacote| {
        p.dano.is_some() || !p.parece_texto || p.indo_ao_fim && tela.oferta.is_none()
    };
    tela.erro.is_some() && tela.nao_abriu().is_none()
        || tela.aviso.is_some()
        || tela.gravacao.as_deref().is_some_and(|g| na_faixa(g, vista))
        || vista.is_some_and(|v| v.mudou || v.pacote.as_ref().is_some_and(do_pacote))
}

/// Como `logs.zip › servidor.log`.
fn nome(tela: &Tela) -> Option<String> {
    let (caminho, entrada) = match (&tela.lista, &tela.vista) {
        (Some(l), _) => (&l.caminho, None),
        (None, Some(v)) => {
            let pacote = v.pacote.as_ref();
            (&v.caminho, pacote.and_then(|p| p.entrada.as_ref()))
        }
        (None, None) => return None,
    };
    let nome = caminho.file_name().unwrap_or_default().to_string_lossy();
    Some(match entrada {
        Some(e) => format!("{nome} › {e}"),
        None => nome.into_owned(),
    })
}

impl Aba {
    fn desenhar(
        &mut self,
        ui: &mut egui::Ui,
        tela: &Tela,
        painel: &mut Painel,
        abertos: &[String],
    ) {
        let ctx = ui.ctx().clone();
        if tela.vazia() && tela.erro.is_none() {
            self.caminho = None; // a extração foi recusada ou cancelada
        }
        if !(self.escolha.as_ref().zip(tela.lista.as_ref())).is_some_and(|(e, l)| e.serve(l)) {
            self.escolha = tela.lista.clone().map(lista::Escolha::nova);
        }
        // Com a lista na tela, o que estava aberto espera atrás dela.
        let vista = tela.vista.as_ref().filter(|_| self.escolha.is_none());
        if let Some(v) = vista
            && v.geracao != self.geracao
        {
            self.geracao = v.geracao;
            self.busca.limpar();
            self.filtro.limpar();
            self.periodo.recomecar();
            self.campos.recomecar();
            self.menu = None;
            self.atual = None;
            self.linhas_novas = 0;
            self.esquecer_a_edicao();
        }
        if let Some(v) = vista {
            // Salvar como troca o arquivo da aba.
            if v.edicao.is_some() && self.caminho.as_ref() != Some(&v.caminho) {
                self.caminho = Some(v.caminho.clone());
            }
        }
        if let Some(v) = vista
            && self.selecao.as_ref().is_some_and(|s| !s.vale(v))
        {
            self.selecao = None;
        }
        if let Some(v) = vista {
            self.seguir_o_cursor(&ctx, v);
        }
        if tela.pergunta.is_some() {
            self.teclas_da_extracao(&ctx);
        }
        self.atalhos(&ctx, vista.is_some());

        let nome = nome(tela);
        if nome != self.titulo {
            self.titulo = nome;
            self.coluna = 0;
        }

        let abriu = self.busca.focar || self.filtro.focar;
        let com_lateral = self.lateral && vista.is_some();
        let cabe_a_lateral = painel.repartir(ui.max_rect().width(), com_lateral, abriu);
        let c = tema::cores(ui);
        let barra = |x, y| {
            let margem = egui::Margin::symmetric(x, y);
            egui::Frame::new().fill(c.barra).inner_margin(margem)
        };
        if let Some(v) = vista {
            egui::Panel::top("superior")
                .exact_size(34.0)
                .frame(barra(10, 3))
                .show(ui, |ui| self.barra_superior(ui, v));
        }
        let da_edicao = self.ha_mensagem_da_edicao(tela);
        if self.virada.is_some() || da_edicao || ha_mensagens(tela, vista.map(|v| &**v)) {
            egui::Panel::top("mensagens")
                .show_separator_line(false)
                .frame(barra(0, 0))
                .show(ui, |ui| self.mensagens(ui, tela, vista.map(|v| &**v)));
        }
        if let Some(v) = vista {
            egui::Panel::bottom("status")
                .exact_size(28.0)
                .frame(barra(10, 3))
                .show(ui, |ui| self.status(ui, v));
        }
        painel.mostrar(ui, abertos);
        if let Some(v) = vista {
            if cabe_a_lateral {
                self.mostrar_lateral(ui, v);
            } else {
                self.esquecer_o_foco();
            }
            self.enviar_pendentes(&ctx, v);
        }
        let fundo = egui::Frame::new().fill(c.fundo);
        let centro = egui::CentralPanel::default().frame(fundo);
        // Com outro identificador, arrastar uma barra em uma aba não continua na outra.
        let id = self.id;
        let conteudo = |ui: &mut egui::Ui| match &mut self.escolha {
            Some(e) => {
                if let Some(p) = e.mostrar(ui, &tela.andamento_da_lista) {
                    self.leitura.pedir(p);
                }
            }
            None => match vista {
                Some(v) => self.linhas(ui, v),
                None => self.sem_texto(ui, tela),
            },
        };
        centro.show(ui, |ui| ui.push_id(("aba", id), conteudo));
        self.dialogo_ir_para(&ctx);
        if let Some(p) = &tela.pergunta {
            self.dialogo_de_extracao(&ctx, p);
        }
    }
}

#[cfg(test)]
mod testes;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamanhos_legiveis() {
        assert_eq!(tamanho_legivel(0), "0 bytes");
        assert_eq!(tamanho_legivel(1023), "1023 bytes");
        assert_eq!(tamanho_legivel(1536), "1,5 KB");
        assert_eq!(tamanho_legivel(10_737_418_205), "10,0 GB");
        assert_eq!(tamanho_legivel(100 << 30), "100,0 GB");
    }

    #[test]
    fn recorta_colunas_com_tabulacao() {
        let texto = |t: &str, inicio, n| recorte(t, inicio, n, &[]).0;
        assert_eq!(texto("abcdef", 2, 3), "cde");
        assert_eq!(texto("ação", 1, 2), "çã");
        assert_eq!(texto("a\tb", 0, 9), "a   b");
        assert_eq!(texto("a\tb", 2, 9), "  b");
        assert_eq!(texto("abc", 9, 5), "");
        assert_eq!(colunas("a\tb"), 5);
    }

    #[test]
    fn destaques_acompanham_o_recorte() {
        // (texto, primeira coluna, colunas, trecho, o que fica destacado)
        for (texto, inicio, n, d, esperado) in [
            ("um erro aqui", 0, 99, 3..7, "erro"),
            ("um erro aqui", 5, 99, 3..7, "ro"),
            ("um erro aqui", 0, 5, 3..7, "er"),
            ("um erro aqui", 8, 99, 3..7, ""),
            ("ação\tção", 0, 99, 1..12, "ção    ção"),
        ] {
            let (linha, trechos) = recorte(texto, inicio, n, &[d]);
            let achado: String = trechos.into_iter().map(|t| &linha[t]).collect();
            assert_eq!(achado, esperado, "{texto:?} {inicio} {n}");
        }
        assert_eq!(recorte("a b a", 0, 99, &[0..1, 4..5]).1, [0..1, 4..5]);
    }
}
