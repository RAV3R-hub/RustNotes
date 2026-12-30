//! A janela inteira, sem abrir janela: os eventos vão direto para o `egui` e as posições
//! dos botões saem dos textos que foram desenhados.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use eframe::egui::{
    Event, FullOutput, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, Shape,
    TouchPhase,
};

mod abas;
mod edicao;
mod extrair;
mod favoritos;
mod filtros;
mod fotos;
mod lateral;
mod menu;
mod selecao;

use super::extrair::Sistema;
use super::lateral::ESPERA_DO_FILTRO;
use super::*;
use crate::leitura::tests::{abrir_pacote_teste, abrir_teste};

const LARGURA: f32 = 1200.0;
const ALTURA: f32 = 800.0;

#[derive(Debug)]
struct ArquivoSolto(PathBuf);
impl egui::DroppedFile for ArquivoSolto {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("o leitor não deve carregar o arquivo inteiro".into())
    }
}

struct Robo {
    ctx: egui::Context,
    janela: Janela,
    tamanho: egui::Vec2,
    quadros: u32,
    textos: Vec<(String, Rect, Rect)>,
    /// Trechos desenhados com cor de fundo.
    destacados: Vec<String>,
    /// O que iria para a área de transferência, que aqui não é a do Windows.
    copiados: Vec<String>,
    /// O que a janela pediu ao Windows.
    comandos: Vec<egui::ViewportCommand>,
    /// A pasta do usuário, que aqui não é a do Windows.
    pasta: Arc<tempfile::TempDir>,
    /// Só para fotografar a janela.
    camera: Option<fotos::Camera>,
}

impl Robo {
    fn novo(arquivo: Option<&Path>) -> Self {
        Self::com_leitura(Leitura::iniciar_com(abrir_teste, || {}), arquivo)
    }

    /// Espera o texto ou a lista de um pacote de verdade.
    fn no_pacote(arquivo: &Path) -> Self {
        let leitura = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
        leitura.pedir(Pedido::Abrir(arquivo.into()));
        let mut r = Self::com_leitura(leitura, None);
        r.ate("abrir o pacote", |r| {
            let t = r.aba().leitura.tela();
            t.vista.is_some() || t.lista.is_some()
        });
        r.quadro(vec![]);
        r
    }

    fn com_leitura(leitura: Leitura, arquivo: Option<&Path>) -> Self {
        let pasta = Arc::new(tempfile::tempdir().unwrap());
        Self::do_usuario(pasta, leitura, arquivo)
    }

    fn do_usuario(pasta: Arc<tempfile::TempDir>, leitura: Leitura, arquivo: Option<&Path>) -> Self {
        let ctx = egui::Context::default();
        if let Some(a) = arquivo {
            leitura.pedir(Pedido::Abrir(a.into()));
        }
        let mut robo = Self {
            janela: {
                let primeira = std::cell::Cell::new(Some(leitura));
                let nova = move || {
                    let abrir = || Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
                    primeira.take().unwrap_or_else(abrir)
                };
                let painel = Painel::novo(Some(pasta.path().into()), &ctx);
                Janela::com_leituras(Box::new(nova), None, painel)
            },
            ctx,
            pasta,
            tamanho: vec2(LARGURA, ALTURA),
            quadros: 0,
            textos: Vec::new(),
            destacados: Vec::new(),
            copiados: Vec::new(),
            comandos: Vec::new(),
            camera: None,
        };
        robo.janela.sistema = Sistema {
            salvar: Arc::new(|_| panic!("um diálogo do Windows")),
            mostrar: Arc::new(|_| panic!("o Explorador de Arquivos")),
            abrir_link: Arc::new(|_| panic!("o navegador")),
        };
        tema::aplicar(&robo.ctx);
        robo.quadro(vec![]);
        if arquivo.is_some() {
            robo.ate("abrir", |r| r.aba().leitura.tela().vista.is_some());
        }
        robo
    }

    fn aba_mut(&mut self) -> &mut Aba {
        &mut self.janela.abas[self.janela.ativa]
    }

    fn aba(&self) -> &Aba {
        &self.janela.abas[self.janela.ativa]
    }

    fn entrada(&mut self, events: Vec<Event>) -> RawInput {
        self.quadros += 1;
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.tamanho)),
            time: Some(f64::from(self.quadros) / 60.0),
            events,
            ..Default::default()
        }
    }

    fn quadro(&mut self, eventos: Vec<Event>) {
        let entrada = self.entrada(eventos);
        self.rodar(entrada);
    }

    fn rodar(&mut self, entrada: RawInput) {
        let janela = &mut self.janela;
        let mut saida: FullOutput = self.ctx.run_ui(entrada, |ui| {
            janela.conferir_saida(ui.ctx());
            janela.desenhar(ui, None);
        });
        for v in saida.viewport_output.values_mut() {
            self.comandos.append(&mut v.commands);
        }
        if let Some(c) = &mut self.camera {
            c.ver(&self.ctx, self.tamanho, &saida);
        }
        // Sem placa de vídeo ninguém consome as texturas.
        saida.textures_delta.clear();
        for a in &janela.abas {
            self.copiados.extend(a.leitura.pegar_copiado());
        }
        for c in saida.platform_output.commands.drain(..) {
            if let egui::OutputCommand::CopyText(t) = c {
                self.copiados.push(t);
            }
        }
        self.textos.clear();
        self.destacados.clear();
        for s in &saida.shapes {
            juntar_textos(&s.shape, s.clip_rect, &mut self.textos);
            juntar_destaques(&s.shape, &mut self.destacados);
        }
    }

    fn ate(&mut self, o_que: &str, cond: impl Fn(&Self) -> bool) {
        let t = Instant::now();
        while !cond(self) {
            let demorou = t.elapsed() > Duration::from_secs(30);
            assert!(!demorou, "não aconteceu: {o_que}\n{:?}", self.textos);
            std::thread::sleep(Duration::from_millis(2));
            self.quadro(vec![]);
        }
    }

    fn onde(&self, texto: &str) -> Option<Rect> {
        let achado = self.textos.iter().find(|t| t.0 == texto);
        achado.map(|t| t.1)
    }

    fn contem(&self, parte: &str) -> bool {
        self.textos.iter().any(|t| t.0.contains(parte))
    }

    fn ate_mostrar(&mut self, parte: &str) {
        self.ate(parte, |r| r.contem(parte));
    }

    fn soltar_arquivos(&mut self, caminhos: &[PathBuf]) {
        let mut entrada = self.entrada(vec![]);
        let soltos = caminhos
            .iter()
            .map(|c| Arc::new(ArquivoSolto(c.clone())) as _);
        entrada.dropped_files = soltos.collect();
        self.rodar(entrada);
    }

    fn botao(&mut self, pos: Pos2, pressed: bool) {
        self.quadro(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }

    fn clicar(&mut self, texto: &str) {
        self.clicar_no(texto, 0);
    }

    /// Clica na ocorrência `n` de um texto que se repete, como `Aa`.
    fn clicar_no(&mut self, texto: &str, n: usize) {
        let achar = |r: &Self| {
            let mut iguais = r.textos.iter().filter(|t| t.0 == texto);
            iguais.nth(n).map(|t| t.1.center())
        };
        self.ate(texto, |r| achar(r).is_some());
        let pos = achar(self).unwrap();
        // No mesmo quadro: em outro, um número que cresce já teria empurrado o botão.
        let botao = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.quadro(vec![Event::PointerMoved(pos), botao(true), botao(false)]);
        self.quadro(vec![]);
    }

    /// Clica em um item do menu de cima.
    fn no_menu(&mut self, menu: &str, item: &str) {
        self.clicar(menu);
        self.quadro(vec![]);
        self.clicar(item);
        self.quadro(vec![]);
    }

    /// Aperta e solta em quadros seguidos, como em um clique rápido.
    fn clicar_em(&mut self, pos: Pos2) {
        self.botao(pos, true);
        self.botao(pos, false);
    }

    fn arrastar(&mut self, de: Pos2, para: Pos2) {
        self.quadro(vec![Event::PointerMoved(de)]);
        self.botao(de, true);
        self.quadro(vec![Event::PointerMoved(de.lerp(para, 0.5))]);
        self.quadro(vec![Event::PointerMoved(para)]);
        self.botao(para, false);
        self.quadro(vec![]);
    }

    fn tecla(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            let evento = Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            self.quadro(vec![evento]);
        }
    }

    fn roda(&mut self, linhas: f32) {
        self.quadro(vec![
            Event::PointerMoved(pos2(600.0, 400.0)),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, -linhas),
                phase: TouchPhase::Move,
                source: MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            },
        ]);
        for _ in 0..60 {
            self.quadro(vec![]);
        }
    }

    fn ir_para(&mut self, numero: &str) {
        self.tecla(Key::G, Modifiers::CTRL);
        self.quadro(vec![]);
        self.quadro(vec![Event::Text(numero.into())]);
        self.tecla(Key::Enter, Modifiers::NONE);
    }

    fn digitar(&mut self, texto: &str) {
        self.quadro(vec![Event::Text(texto.into())]);
    }

    fn buscar(&mut self, texto: &str) {
        self.tecla(Key::F, Modifiers::CTRL);
        self.digitar(texto);
        self.tecla(Key::Enter, Modifiers::NONE);
    }

    fn filtrar(&mut self, texto: &str) {
        self.tecla(Key::F, Modifiers::CTRL | Modifiers::SHIFT);
        self.digitar(texto);
    }

    fn linha_atual(&self) -> Option<String> {
        let v = self.vista();
        let mut linhas = v.linhas.iter();
        let l = linhas.find(|l| Some(l.offset) == v.atual)?;
        Some(l.text.clone())
    }

    fn vista(&self) -> Arc<Vista> {
        self.aba().leitura.tela().vista.unwrap()
    }
}

fn juntar_textos(forma: &Shape, recorte: Rect, saida: &mut Vec<(String, Rect, Rect)>) {
    match forma {
        Shape::Vec(v) => v.iter().for_each(|s| juntar_textos(s, recorte, saida)),
        Shape::Text(t) => {
            let onde = t.galley.rect.translate(t.pos.to_vec2());
            if recorte.intersects(onde) {
                saida.push((t.galley.text().to_owned(), onde, recorte));
            }
        }
        _ => {}
    }
}

fn curta() -> Robo {
    let mut r = Robo::novo(Some(Path::new("curta")));
    r.ate_mostrar("5.000 linhas");
    r
}

#[test]
fn sem_arquivo_mostra_como_abrir() {
    let mut r = Robo::novo(None);
    r.ate_mostrar("Abra um arquivo com Ctrl+O");
    // Ainda não há onde ir.
    r.tecla(Key::G, Modifiers::CTRL);
    assert!(!r.contem("Cancelar"));
}

#[test]
fn ir_para_linha_pelo_menu_e_pelo_teclado() {
    let mut r = curta();
    r.no_menu("Localizar", "Ir para linha…");
    r.ate_mostrar("Cancelar");
    r.quadro(vec![Event::Text("1.234".into())]);
    r.clicar("Ir");
    r.ate("linha 1.234 no topo", |r| {
        r.vista().linhas[0].text == "linha 1233"
    });
    assert!(!r.contem("Cancelar"), "o diálogo devia ter fechado");

    r.ir_para("4000");
    r.ate_mostrar("linha 3999");
    assert!(r.onde("4.000").is_some(), "número da linha na margem");

    r.ir_para("9000");
    r.ate_mostrar("O arquivo tem 5.000 linhas.");
    r.clicar("Fechar");
    r.ate("aviso fechado", |r| !r.contem("O arquivo tem"));
}

#[test]
fn escape_e_cancelar_fecham_o_dialogo() {
    let mut r = curta();
    r.tecla(Key::G, Modifiers::CTRL);
    r.ate_mostrar("Cancelar");
    r.tecla(Key::Escape, Modifiers::NONE);
    r.ate("fechar com Esc", |r| !r.contem("Cancelar"));
    r.tecla(Key::G, Modifiers::CTRL);
    r.clicar("Cancelar");
    r.ate("fechar com Cancelar", |r| !r.contem("Cancelar"));
    assert_eq!(r.vista().topo, 0);
}

#[test]
fn roda_do_mouse_rola_nos_dois_sentidos() {
    let mut r = curta();
    r.roda(3.0);
    r.ate("rolar para baixo", |r| r.vista().topo > 0);
    r.roda(-10.0);
    r.ate("voltar ao começo", |r| r.vista().topo == 0);
}

#[test]
fn barra_vertical_vai_ao_fim_e_volta() {
    let mut r = curta();
    let x = LARGURA - LARGURA_DA_BARRA / 2.0;
    r.arrastar(pos2(x, 100.0), pos2(x, ALTURA));
    r.ate("última linha", |r| r.onde("linha 4999").is_some());
    r.arrastar(pos2(x, 700.0), pos2(x, 0.0));
    r.ate("primeira linha", |r| r.onde("linha 0").is_some());
}

#[test]
fn barra_horizontal_mostra_o_fim_da_linha() {
    let mut arquivo = tempfile::NamedTempFile::new().unwrap();
    writeln!(arquivo, "{}FIM", "x".repeat(1000)).unwrap();
    let mut r = Robo::novo(Some(arquivo.path()));
    r.ate_mostrar("xxx");
    assert!(!r.contem("FIM"));
    let y = r.onde("UTF-8").unwrap().top() - LARGURA_DA_BARRA;
    r.arrastar(pos2(300.0, y), pos2(LARGURA, y));
    r.ate_mostrar("FIM");
}

#[test]
fn menu_troca_a_codificacao() {
    let mut arquivo = tempfile::NamedTempFile::new().unwrap();
    arquivo.write_all("ação\n".as_bytes()).unwrap();
    let mut r = Robo::novo(Some(arquivo.path()));
    r.ate_mostrar("ação");
    r.clicar("UTF-8");
    r.clicar("Windows-1252");
    r.ate_mostrar("aÃ§Ã£o");
    assert_eq!(r.vista().codificacao, TextEncoding::Windows1252);
}

#[test]
fn parar_a_indexacao_e_linha_ainda_nao_indexada() {
    let mut r = Robo::novo(Some(Path::new("lenta")));
    r.ir_para("9000000");
    r.ate_mostrar("Essa linha ainda não foi indexada");
    r.clicar("Parar");
    r.ate_mostrar("Indexação parada em");
}

#[test]
fn arquivo_solto_na_janela_e_aberto() {
    let mut r = Robo::novo(None);
    let mut entrada = r.entrada(vec![]);
    entrada.dropped_files = vec![Arc::new(ArquivoSolto("curta".into()))];
    r.rodar(entrada);
    r.ate_mostrar("linha 0");
}

#[test]
fn recarregar_depois_que_o_arquivo_encolhe() {
    let mut arquivo = tempfile::NamedTempFile::new().unwrap();
    write!(arquivo, "{}", "antes\n".repeat(100)).unwrap();
    let mut r = Robo::novo(Some(arquivo.path()));
    r.ate_mostrar("antes");
    std::fs::write(arquivo.path(), "depois\n").unwrap();
    r.ate_mostrar("O arquivo mudou no disco.");
    r.clicar("Recarregar");
    r.ate_mostrar("depois");
    r.ate("faixa some", |r| !r.contem("O arquivo mudou no disco."));
}

#[test]
fn erro_ao_abrir_aparece_e_pode_ser_fechado() {
    let mut r = curta();
    r.aba()
        .leitura
        .pedir(Pedido::Abrir("não existe.log".into()));
    r.ate_mostrar("Não foi possível abrir não existe.log");
    assert!(r.contem("linha 0"), "o arquivo anterior continua aberto");
    r.clicar("Fechar");
    r.ate("erro fechado", |r| !r.contem("Não foi possível"));
}

#[test]
fn a_primeira_linha_nao_encosta_na_barra_superior() {
    let r = curta();
    // O texto do arquivo só pode ser desenhado abaixo da barra: o recorte começa nela.
    let (_, linha, area) = r.textos.iter().find(|t| t.0 == "linha 0").unwrap();
    let (linha, barra) = (linha.top(), area.top());
    assert!(linha - barra >= 3.0, "{barra} {linha}");
}

fn juntar_destaques(forma: &Shape, saida: &mut Vec<String>) {
    match forma {
        Shape::Vec(v) => v.iter().for_each(|s| juntar_destaques(s, saida)),
        Shape::Text(t) => {
            let job = &t.galley.job;
            for s in &job.sections {
                if s.format.background != Color32::TRANSPARENT {
                    saida.push(job.text[s.byte_range.start.0..s.byte_range.end.0].to_owned());
                }
            }
        }
        _ => {}
    }
}

const F3: Key = Key::F3;

#[test]
fn buscar_avanca_volta_e_destaca() {
    let mut r = curta();
    r.buscar("LINHA 49");
    r.ate("primeira", |r| {
        r.linha_atual().as_deref() == Some("linha 49")
    });
    r.ate("destaque", |r| r.destacados == ["linha 49"]);
    // O campo continua com o foco: Enter avança e Shift+Enter volta
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate("segunda", |r| {
        r.linha_atual().as_deref() == Some("linha 490")
    });
    r.tecla(Key::Enter, Modifiers::SHIFT);
    r.ate("volta", |r| r.linha_atual().as_deref() == Some("linha 49"));
    r.tecla(F3, Modifiers::NONE);
    r.ate("F3", |r| r.linha_atual().as_deref() == Some("linha 490"));
    r.tecla(F3, Modifiers::SHIFT);
    r.ate("Shift+F3", |r| {
        r.linha_atual().as_deref() == Some("linha 49")
    });
    r.clicar("Próxima");
    r.ate("botão", |r| {
        r.linha_atual().as_deref() == Some("linha 490")
    });
    r.clicar("Anterior");
    r.ate("botão", |r| r.linha_atual().as_deref() == Some("linha 49"));
    r.ate_mostrar("111 linhas encontradas");
    r.clicar("Anterior");
    r.ate_mostrar("continuou do fim");
    r.clicar("Limpar busca");
    r.ate("limpar", |r| {
        r.vista().busca.is_none() && r.destacados.is_empty()
    });
    r.tecla(Key::Escape, Modifiers::NONE);
    r.tecla(Key::Home, Modifiers::CTRL);
    r.ate("teclado no texto", |r| r.vista().topo == 0);
}

#[test]
fn f3_usa_o_que_esta_escrito_no_campo() {
    let mut r = curta();
    r.buscar("linha 10");
    r.ate("linha 10", |r| {
        r.linha_atual().as_deref() == Some("linha 10")
    });
    r.tecla(Key::Escape, Modifiers::NONE);
    r.tecla(Key::F, Modifiers::CTRL);
    r.digitar("linha 20");
    r.tecla(F3, Modifiers::NONE);
    r.ate("linha 20", |r| {
        r.linha_atual().as_deref() == Some("linha 20")
    });
}

#[test]
fn filtrar_e_limpar() {
    let mut r = curta();
    r.filtrar("77");
    r.ate_mostrar("95 linhas filtradas");
    assert!(r.onde("linha 77").is_some() && r.onde("linha 78").is_none());
    assert!(r.onde("78").is_some(), "número original na margem");
    r.clicar("Limpar filtros");
    r.ate("sem filtro", |r| r.vista().filtro.is_none());
    r.ate_mostrar("linha 78");
    r.filtrar("ausente");
    r.ate_mostrar("Nenhuma linha corresponde ao filtro.");
}

#[test]
fn filtro_espera_a_digitacao_terminar() {
    let mut r = curta();
    r.filtrar("7");
    r.digitar("7");
    r.quadro(vec![]);
    assert!(r.vista().filtro.is_none(), "ainda não passaram 300 ms");
    r.ate_mostrar("95 linhas filtradas");
    // Enter não espera
    r.digitar("7");
    assert!(r.aba().filtro.mudou_em.is_some());
    r.tecla(Key::Enter, Modifiers::NONE);
    assert!(r.aba().filtro.mudou_em.is_none(), "enviado na hora");
    r.ate("777", |r| {
        r.vista().filtro.as_ref().is_some_and(|f| f.total == 5)
    });
}

#[test]
fn botoes_de_maiusculas_e_regex() {
    let mut r = curta();
    r.filtrar("LINHA 1.$");
    r.ate_mostrar("Nenhuma linha corresponde");
    r.clicar_no(".*", 1);
    r.ate_mostrar("10 linhas filtradas");
    r.clicar_no("Aa", 1);
    r.ate_mostrar("Nenhuma linha corresponde");
    r.clicar_no("Aa", 1);
    r.ate_mostrar("10 linhas filtradas");
    // Os botões da busca são outros
    r.buscar("1[5-6]");
    r.ate_mostrar("Nenhuma linha encontrada.");
    r.clicar_no(".*", 0);
    r.tecla(F3, Modifiers::NONE);
    r.ate("linha 15", |r| {
        r.linha_atual().as_deref() == Some("linha 15")
    });
}

#[test]
fn regex_invalida_aparece_junto_ao_campo() {
    let mut r = curta();
    r.filtrar("77");
    r.ate_mostrar("95 linhas filtradas");
    r.clicar_no(".*", 1);
    r.tecla(Key::F, Modifiers::CTRL | Modifiers::SHIFT);
    r.digitar("(");
    r.ate_mostrar("Regex inválida");
    assert!(r.contem("95 linhas filtradas") && r.onde("linha 77").is_some());
    let campo = r.onde("Filtrar linhas").unwrap();
    let erro = r.textos.iter().find(|t| t.0.contains("Regex inv")).unwrap();
    let abaixo = erro.1.top() - campo.bottom();
    assert!((0.0..60.0).contains(&abaixo), "{abaixo}");
    r.digitar("7)");
    r.ate("erro some", |r| !r.contem("Regex inválida"));
}

#[test]
fn digitar_nao_rola_o_texto() {
    let mut r = curta();
    r.tecla(Key::F, Modifiers::CTRL);
    r.digitar("abc");
    for k in [Key::PageDown, Key::ArrowDown, Key::ArrowRight, Key::End] {
        r.tecla(k, Modifiers::NONE);
    }
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(2));
        r.quadro(vec![]);
    }
    assert_eq!((r.vista().topo, r.aba().coluna), (0, 0));
}

#[test]
fn resultado_longe_na_horizontal_aparece() {
    let mut arquivo = tempfile::NamedTempFile::new().unwrap();
    writeln!(arquivo, "{}ALVO{}", "x".repeat(2000), "y".repeat(2000)).unwrap();
    let mut r = Robo::novo(Some(arquivo.path()));
    r.buscar("alvo");
    r.ate("destaque", |r| r.destacados == ["ALVO"]);
}

fn gravar(arquivo: &Path, linhas: std::ops::Range<u32>) {
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(arquivo)
        .unwrap();
    let t: String = linhas.map(|i| format!("linha {i}\n")).collect();
    f.write_all(t.as_bytes()).unwrap();
}

#[test]
fn ao_vivo_tem_tres_estados_e_so_o_botao_retoma() {
    let arquivo = tempfile::NamedTempFile::new().unwrap();
    gravar(arquivo.path(), 0..200);
    let mut r = Robo::novo(Some(arquivo.path()));
    r.clicar("○ Ao vivo");
    r.ate("ligado", |r| r.onde("● Ao vivo").is_some());
    r.ate_mostrar("linha 199");
    gravar(arquivo.path(), 200..300);
    r.ate_mostrar("linha 299");

    r.roda(-5.0);
    r.ate_mostrar("● Ao vivo pausado");
    gravar(arquivo.path(), 300..312);
    r.ate_mostrar("12 linhas novas");
    // O aviso leva ao fim, sem retomar
    r.clicar("12 linhas novas");
    r.ate_mostrar("linha 311");
    r.ate("aviso some", |r| !r.contem("linhas novas"));
    assert!(r.contem("● Ao vivo pausado"));
    // Voltar ao fim com a roda, a barra ou Ctrl+End também não retoma
    r.roda(-5.0);
    r.roda(20.0);
    r.tecla(Key::End, Modifiers::CTRL);
    let x = LARGURA - LARGURA_DA_BARRA / 2.0;
    r.arrastar(pos2(x, 400.0), pos2(x, ALTURA));
    r.ate("no fim", |r| r.vista().topo == r.vista().topo_do_fim);
    let topo = r.vista().topo;
    gravar(arquivo.path(), 312..313);
    r.ate_mostrar("1 linha nova");
    assert!(r.contem("● Ao vivo pausado"));
    assert_eq!(r.vista().topo, topo);

    r.clicar("● Ao vivo pausado");
    r.ate("ligado", |r| r.onde("● Ao vivo").is_some());
    r.ate_mostrar("linha 312");
    r.tecla(Key::L, Modifiers::CTRL);
    r.ate_mostrar("○ Ao vivo");
}

#[test]
fn parar_vira_continuar() {
    let mut r = Robo::novo(Some(Path::new("lenta")));
    r.clicar("Parar");
    r.clicar("Continuar");
    r.ate_mostrar("Indexando:");
}

#[test]
fn abrir_outro_arquivo_limpa_os_campos() {
    let mut r = curta();
    r.filtrar("77");
    r.ate_mostrar("95 linhas filtradas");
    r.aba().leitura.pedir(Pedido::Abrir("curta".into()));
    r.ate("sem filtro", |r| r.vista().filtro.is_none());
    r.ate("campo vazio", |r| r.onde("77").is_none());
    r.ate("texto todo", |r| r.onde("linha 1").is_some());
}

/// Com a janela ocupada, o texto e o Enter chegam no mesmo quadro.
#[test]
fn enter_no_mesmo_quadro_do_texto() {
    let enter = |modifiers| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let mut r = curta();
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![Event::Text("linha 20".into()), enter(Modifiers::NONE)]);
    r.ate("busca", |r| r.linha_atual().as_deref() == Some("linha 20"));
    r.tecla(Key::F, Modifiers::CTRL | Modifiers::SHIFT);
    r.quadro(vec![Event::Text("77".into()), enter(Modifiers::NONE)]);
    assert!(r.aba().filtro.mudou_em.is_none(), "enviado na hora");
    r.ate_mostrar("95 linhas filtradas");
}

fn da_rede() -> Robo {
    let mut r = Robo::novo(Some(Path::new("rede")));
    r.ate_mostrar("Arquivo na rede, linhas não numeradas");
    r
}

#[test]
fn na_rede_navega_sem_numerar() {
    let mut r = da_rede();
    r.tecla(Key::End, Modifiers::CTRL);
    r.ate("última linha", |r| r.onde("linha 4999").is_some());
    r.roda(-10.0);
    r.ate("rolar para cima", |r| r.onde("linha 4999").is_none());
    let x = LARGURA - LARGURA_DA_BARRA / 2.0;
    r.arrastar(pos2(x, 700.0), pos2(x, 0.0));
    r.ate("primeira linha", |r| r.onde("linha 0").is_some());
    assert!(r.contem("linhas não numeradas"));
    assert_eq!(r.vista().total, (0, false));
    r.clicar(NUMERAR);
    r.ate_mostrar("5.000 linhas");
}

#[test]
fn na_rede_ir_para_linha_oferece_numerar() {
    let mut r = da_rede();
    r.ir_para("4000");
    r.ate_mostrar("é preciso numerar as linhas");
    assert_eq!(r.vista().total, (0, false));
    r.clicar(NUMERAR);
    r.ate_mostrar("5.000 linhas");
    r.ate("aviso fechado", |r| !r.contem("é preciso numerar"));
    r.ir_para("4000");
    r.ate_mostrar("linha 3999");
}

#[test]
fn na_rede_o_filtro_espera_enter() {
    let mut r = da_rede();
    r.filtrar("linha 499");
    r.ate_mostrar("podem demorar");
    std::thread::sleep(ESPERA_DO_FILTRO * 2);
    r.quadro(vec![]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(r.vista().filtro.is_none(), "filtrou sem ninguém pedir");
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("11 linhas filtradas");
}

#[test]
fn avisa_que_ha_conteudo_novo_e_mostra_com_um_clique() {
    let pasta = tempfile::tempdir().unwrap();
    let p = pasta.path().join("a.log");
    std::fs::write(&p, "linha 0\n").unwrap();
    let mut r = Robo::novo(Some(&p));
    r.ate_mostrar("linha 0");
    let mut quem_grava = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
    quem_grava.write_all(b"linha 1\n").unwrap();
    r.ate_mostrar("Há conteúdo novo");
    assert!(!r.contem("linha 1"));
    r.clicar("Há conteúdo novo");
    r.ate_mostrar("linha 1");
    assert!(!r.contem("Há conteúdo novo"));
    quem_grava.write_all(b"linha 2\n").unwrap();
    r.ate_mostrar("Há conteúdo novo");
    r.tecla(Key::F5, Modifiers::NONE);
    r.ate_mostrar("linha 2");
    assert!(!r.contem("Há conteúdo novo"));
}

fn linhas_de(n: usize) -> String {
    // O número embaralhado evita que tudo caiba nos primeiros bytes.
    let linha = |i: usize| format!("linha {i} {}\n", i * 104_729 % 99_991);
    (0..n).map(linha).collect()
}

fn gz(pasta: &Path, texto: &str) -> PathBuf {
    let p = pasta.join("a.log.gz");
    let arq = std::fs::File::create(&p).unwrap();
    let mut g = flate2::write::GzEncoder::new(arq, flate2::Compression::fast());
    g.write_all(texto.as_bytes()).unwrap();
    g.finish().unwrap();
    p
}

fn zip(pasta: &Path, entradas: &[(&str, &str)]) -> PathBuf {
    let p = pasta.join("logs.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    for (nome, texto) in entradas {
        let o = zip::write::SimpleFileOptions::default();
        z.start_file(*nome, o).unwrap();
        z.write_all(texto.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    p
}

fn pela_rede(p: &Path) -> PathBuf {
    format!("rede:{}", p.display()).into()
}

#[test]
fn gz_abre_direto_e_so_para_leitura() {
    let pasta = tempfile::tempdir().unwrap();
    let mut r = Robo::no_pacote(&gz(pasta.path(), &linhas_de(5000)));
    r.ate_mostrar("5.000 linhas");
    assert!(r.contem("Somente leitura") && !r.contem("Ao vivo"));
    assert!(!r.contem("Arquivos do pacote"));
    r.ate("contagem final", |r| !r.contem("até agora"));
    r.tecla(Key::L, Modifiers::CTRL);
    r.tecla(Key::End, Modifiers::CTRL);
    r.ate_mostrar("linha 4999 ");
    r.ir_para("1234");
    r.ate_mostrar("linha 1233 ");
    r.buscar("linha 4321 ");
    r.ate("achar", |r| {
        r.linha_atual()
            .is_some_and(|l| l.starts_with("linha 4321 "))
    });
    r.filtrar("linha 499");
    r.ate_mostrar("11 linhas filtradas");
}

#[test]
fn lista_do_zip_pelo_teclado_e_pelo_mouse() {
    let pasta = tempfile::tempdir().unwrap();
    let p = zip(
        pasta.path(),
        &[
            ("a.log", "texto a\n"),
            ("b.log", "texto b\n"),
            ("c/d.txt", "texto d\n"),
        ],
    );
    let mut r = Robo::no_pacote(&p);
    r.ate_mostrar("Escolha um arquivo de logs.zip");
    assert!(r.contem("3 arquivos") && r.contem("8 bytes"));
    // Atalhos do texto não valem aqui.
    r.tecla(Key::G, Modifiers::CTRL);
    assert!(!r.contem("Cancelar"));
    r.tecla(Key::ArrowDown, Modifiers::NONE);
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("texto b");
    assert!(r.contem("b.log") && !r.contem("Escolha"));
    assert_eq!(r.janela.titulo, "RustNotes - logs.zip › b.log");

    r.clicar("Arquivos do pacote");
    r.ate_mostrar("Escolha um arquivo");
    r.tecla(Key::Escape, Modifiers::NONE);
    r.ate_mostrar("texto b");

    r.clicar("Arquivos do pacote");
    r.ate_mostrar("Escolha um arquivo");
    r.digitar("TXT");
    r.ate_mostrar("1 arquivo");
    assert!(!r.contem("a.log"));
    r.clicar("c/d.txt");
    r.ate_mostrar("texto d");
}

#[test]
fn entrada_que_nao_abre_explica_e_mantem_a_lista() {
    let pasta = tempfile::tempdir().unwrap();
    let p = zip(
        pasta.path(),
        &[("a.log", "texto a\n"), ("b.log", "texto b\n")],
    );
    let mut bytes = std::fs::read(&p).unwrap();
    let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    bytes[central + 8] |= 1;
    std::fs::write(&p, bytes).unwrap();
    let mut r = Robo::no_pacote(&p);
    r.ate_mostrar("protegido por senha");
    r.clicar("a.log");
    r.ate_mostrar("Não foi possível abrir a.log: protegido por senha");
    r.clicar("b.log");
    r.ate_mostrar("texto b");
    assert!(!r.contem("Não foi possível"));
}

#[test]
fn pacote_danificado_fica_com_aviso() {
    let pasta = tempfile::tempdir().unwrap();
    let p = gz(pasta.path(), &linhas_de(50_000));
    let bytes = std::fs::read(&p).unwrap();
    std::fs::write(&p, &bytes[..bytes.len() / 2]).unwrap();
    let mut r = Robo::no_pacote(&p);
    r.ate_mostrar("o pacote está incompleto");
    r.tecla(Key::End, Modifiers::CTRL);
    r.ate("fim do que foi lido", |r| r.vista().topo > 100_000);
    r.ate("rolou", |r| r.onde("1").is_none());
    assert!(r.contem("o pacote está incompleto"));
}

#[test]
fn na_rede_o_pacote_so_e_lido_ate_o_fim_quando_pedem() {
    let pasta = tempfile::tempdir().unwrap();
    let p = gz(pasta.path(), &linhas_de(600_000));
    let mut r = Robo::no_pacote(&pela_rede(&p));
    r.ate_mostrar("Pacote na rede, lido até");
    std::thread::sleep(Duration::from_millis(200));
    r.quadro(vec![]);
    assert!(r.vista().total.0 < 600_000);

    r.ir_para("599999");
    r.ate_mostrar("Essa linha ainda não foi lida");
    r.tecla(Key::PageDown, Modifiers::NONE);
    r.ate("oferta some", |r| !r.contem("ainda não foi lida"));

    r.tecla(Key::End, Modifiers::CTRL);
    r.ate_mostrar("Para ir ao fim, é preciso baixar");
    r.tecla(Key::PageUp, Modifiers::NONE);
    r.ate("desistir ao rolar", |r| !r.contem("Para ir ao fim"));

    r.tecla(Key::End, Modifiers::CTRL);
    r.ate_mostrar("Para ir ao fim, é preciso baixar");
    r.clicar(LER_ATE_O_FIM);
    r.ate_mostrar("linha 599999 ");
    r.ate_mostrar("600.000 linhas");
    assert!(!r.contem("Para ir ao fim") && !r.contem("Lendo o pacote"));
}

#[test]
fn imagem_em_pacote_avisa() {
    let pasta = tempfile::tempdir().unwrap();
    let p = zip(
        pasta.path(),
        &[("foto.png", &"\u{1}\u{2}\0\u{3}ab".repeat(500))],
    );
    let mut r = Robo::no_pacote(&p);
    r.ate_mostrar("não parece ser um texto");
}

/// Um `.tar.gz`. `None` no texto é um arquivo grande, que demora para passar.
fn tar_gz(pasta: &Path, entradas: &[(&str, Option<&str>)]) -> PathBuf {
    let p = pasta.join("logs.tar.gz");
    let g = flate2::write::GzEncoder::new(
        std::fs::File::create(&p).unwrap(),
        flate2::Compression::fast(),
    );
    let mut t = tar::Builder::new(g);
    let grande = linhas_de(3_000_000);
    for (nome, texto) in entradas {
        let texto = texto.unwrap_or(&grande);
        let mut h = tar::Header::new_gnu();
        h.set_size(texto.len() as u64);
        t.append_data(&mut h, nome, texto.as_bytes()).unwrap();
    }
    t.into_inner().unwrap().finish().unwrap();
    p
}

#[test]
fn lista_do_tar_gz_cresce_e_da_para_escolher_antes_do_fim() {
    let pasta = tempfile::tempdir().unwrap();
    let p = tar_gz(
        pasta.path(),
        &[
            ("a.log", Some("texto a\n")),
            ("grande.log", None),
            ("z.log", Some("texto z\n")),
        ],
    );
    let mut r = Robo::no_pacote(&p);
    assert!(r.contem("2 arquivos até agora") && r.contem("Procurando arquivos"));
    r.clicar("Parar");
    r.ate_mostrar("Leitura do pacote parada em");
    r.digitar("log");
    r.tecla(Key::ArrowDown, Modifiers::NONE);
    r.clicar("Continuar");
    r.ate_mostrar("3 arquivos");
    r.ate("lista completa", |r| {
        !r.contem("até agora") && !r.contem("Procurando")
    });
    // A que estava marcada continua marcada.
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("linha 0 ");
    r.ate_mostrar("3.000.000 linhas");
    r.tecla(Key::End, Modifiers::CTRL);
    r.ate_mostrar("linha 2999999 ");

    r.clicar("Arquivos do pacote");
    r.ate_mostrar("3 arquivos");
    assert!(!r.contem("até agora"), "não precisa ler de novo");
    r.clicar("z.log");
    r.ate_mostrar("texto z");
}

#[test]
fn tar_gz_com_um_arquivo_so_abre_sozinho_no_fim() {
    let pasta = tempfile::tempdir().unwrap();
    let p = tar_gz(pasta.path(), &[("grande.log", None)]);
    let mut r = Robo::no_pacote(&p);
    assert!(r.contem("1 arquivo até agora"));
    r.ate_mostrar("linha 0 ");
    assert!(r.contem("grande.log") && !r.contem("Escolha"));
}

#[test]
fn tar_gz_na_rede_mostra_a_lista_parcial() {
    let pasta = tempfile::tempdir().unwrap();
    let p = tar_gz(
        pasta.path(),
        &[
            ("a.log", Some("texto a\n")),
            ("grande.log", None),
            ("z.log", Some("texto z\n")),
        ],
    );
    let mut r = Robo::no_pacote(&pela_rede(&p));
    r.ate_mostrar("Pode haver mais arquivos.");
    std::thread::sleep(Duration::from_millis(200));
    r.quadro(vec![]);
    assert!(r.contem("2 arquivos até agora"));
    r.clicar("a.log");
    r.ate_mostrar("texto a");
    r.clicar("Arquivos do pacote");
    r.ate_mostrar("Pode haver mais arquivos.");
    r.clicar(LER_ATE_O_FIM);
    r.ate_mostrar("z.log");
    // Quando o aviso some, as linhas sobem, e o clique cairia fora.
    r.ate("lista completa", |r| !r.contem("até agora"));
    r.clicar("z.log");
    r.ate_mostrar("texto z");
}

#[test]
fn tar_danificado_avisa_na_lista() {
    let pasta = tempfile::tempdir().unwrap();
    let p = tar_gz(
        pasta.path(),
        &[("a.log", Some("texto a\n")), ("grande.log", None)],
    );
    let bytes = std::fs::read(&p).unwrap();
    std::fs::write(&p, &bytes[..bytes.len() / 2]).unwrap();
    let mut r = Robo::no_pacote(&p);
    r.ate_mostrar("Atenção: o pacote está incompleto");
    r.clicar("a.log");
    r.ate_mostrar("texto a");
    assert!(!r.contem("Atenção"), "este está inteiro");
    r.clicar("Arquivos do pacote");
    r.clicar("grande.log");
    r.ate_mostrar("linha 0 ");
    r.ate_mostrar("Atenção: o pacote está incompleto");
}

/// Um `.7z` com todos os arquivos em um bloco só. O PPMd é lento: dá tempo de ver a extração.
fn sete(pasta: &Path, memoria: u32, entradas: &[(&str, &str)]) -> PathBuf {
    use sevenz_rust2::encoder_options::{EncoderOptions, PpmdOptions};
    use sevenz_rust2::{
        ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, SourceReader,
    };
    let p = pasta.join("logs.7z");
    let o = EncoderOptions::Ppmd(PpmdOptions::from_order_memory_size(6, memoria));
    let mut w = ArchiveWriter::create(&p).unwrap();
    w.set_content_methods(vec![
        EncoderConfiguration::new(EncoderMethod::PPMD).with_options(o),
    ]);
    let nomes = entradas.iter().map(|e| ArchiveEntry::new_file(e.0));
    let textos = entradas.iter().map(|e| SourceReader::new(e.1.as_bytes()));
    w.push_archive_entries(nomes.collect(), textos.collect())
        .unwrap();
    w.finish().unwrap();
    p
}

const MEMORIA_COMUM: u32 = 1 << 20;
const MUITA_MEMORIA: u32 = 80 << 20;

#[test]
fn sete_com_um_arquivo_abre_direto_e_mostra_a_extracao() {
    let dir = tempfile::tempdir().unwrap();
    let texto = linhas_de(200_000);
    let p = sete(dir.path(), MEMORIA_COMUM, &[("app.log", &texto)]);
    let mut r = Robo::no_pacote(&p);
    // O começo aparece antes do fim.
    r.ate("o começo", |r| {
        r.contem("linha 1") && r.contem("Descompactando: ")
    });
    assert!(r.contem(" MB") && r.contem("Cancelar descompactação"));
    assert!(!r.contem("Arquivos do pacote"));
    assert!(r.contem("Somente leitura"));
    r.tecla(Key::End, Modifiers::CTRL);
    r.ate_mostrar("200.000 linhas");
    r.ate("o fim", |r| r.contem("linha 199999"));
    assert!(!r.contem("Cancelar descompactação"));
}

#[test]
fn cancelar_a_extracao_fecha_o_texto_ou_volta_a_lista() {
    let dir = tempfile::tempdir().unwrap();
    let texto = linhas_de(200_000);
    let p = sete(dir.path(), MEMORIA_COMUM, &[("app.log", &texto)]);
    let mut r = Robo::no_pacote(&p);
    r.clicar("Cancelar descompactação");
    r.ate_mostrar("Descompactação cancelada");
    r.ate_mostrar("Abra um arquivo com Ctrl+O");
    assert!(r.aba().leitura.tela().vista.is_none());

    let dois = [("app.log", &*texto), ("b.log", "outro\n")];
    let mut r = Robo::no_pacote(&sete(dir.path(), MEMORIA_COMUM, &dois));
    r.clicar("app.log");
    r.clicar("Cancelar descompactação");
    r.ate_mostrar("Descompactação cancelada");
    r.ate_mostrar("Escolha um arquivo de logs.7z");
}

#[test]
fn pacote_solido_avisa_dos_arquivos_anteriores() {
    let dir = tempfile::tempdir().unwrap();
    let texto = linhas_de(200_000);
    let entradas = [("grande.log", &*texto), ("b.log", "o segundo\n")];
    let mut r = Robo::no_pacote(&sete(dir.path(), MEMORIA_COMUM, &entradas));
    r.clicar("b.log");
    r.ate_mostrar("Descompactando antes os arquivos anteriores do pacote (");
    r.ate_mostrar("o segundo");
    r.ate_mostrar("1 linha");
    assert!(!r.contem("Descompactando") && !r.contem("não parece"));
    // Outro arquivo do mesmo pacote substitui este.
    r.clicar("Arquivos do pacote");
    r.clicar("grande.log");
    r.ate_mostrar("linha 1");
}

#[test]
fn muita_memoria_pergunta_antes() {
    let dir = tempfile::tempdir().unwrap();
    let texto = linhas_de(5000);
    let p = sete(dir.path(), MUITA_MEMORIA, &[("app.log", &texto)]);
    let leitura = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
    let mut r = Robo::com_leitura(leitura, None);
    let abrir = |r: &Robo| r.aba().leitura.pedir(Pedido::Abrir(p.clone()));
    abrir(&r);
    r.ate_mostrar("Descompactar para abrir?");
    assert!(r.contem("app.log") && r.contem("81,0 MB de memória") && r.contem("livres no disco"));
    assert!(!r.contem("está na rede"));
    r.tecla(Key::Escape, Modifiers::NONE);
    r.ate("fechar", |r| !r.contem("Descompactar para abrir?"));
    assert!(r.aba().leitura.tela().vista.is_none());

    abrir(&r);
    r.clicar("Descompactar");
    r.ate_mostrar("5.000 linhas");
    r.filtrar("linha 4999");
    r.ate_mostrar("1 linha filtrada");
    // Recarregar não pergunta de novo e mantém o filtro.
    let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
    f.write_all(b"sobra").unwrap();
    drop(f);
    r.clicar("Recarregar");
    r.ate("recarregar", |r| !r.contem("O arquivo mudou"));
    r.ate_mostrar("1 linha filtrada");
    assert!(r.contem("5.000 linhas") && !r.contem("Descompactar para abrir?"));
}

#[test]
fn sete_na_rede_sempre_pergunta() {
    let dir = tempfile::tempdir().unwrap();
    let texto = linhas_de(5000);
    let entradas = [("app.log", &*texto), ("b.log", "outro\n")];
    let p = sete(dir.path(), MEMORIA_COMUM, &entradas);
    let mut r = Robo::no_pacote(&pela_rede(&p));
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("O pacote está na rede e será baixado");
    r.tecla(Key::Enter, Modifiers::NONE);
    // Já no disco, as linhas são numeradas sem ninguém pedir.
    r.ate_mostrar("5.000 linhas");
    assert!(!r.contem("Descompactar para abrir?"));
}
