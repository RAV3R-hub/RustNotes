//! Fotografa a janela, com arquivos inventados, para o README e para conferir o visual:
//!
//! `cargo test -p rustnotes -- --ignored fotografar`
//!
//! As imagens ficam em `target/fotos`, ou na pasta da variável `RUSTNOTES_FOTOS`.

use std::io::Write;

use eframe::egui::FullOutput;

use rustnotes_core::favoritos::lista::Mudanca;

use super::favoritos::{Cena, categoria, favorito};
use super::*;
use crate::cpu::pintor::Pintor;

const ESCALA: f32 = 1.5;
/// Uma letra que as pastas de mentira usam.
const LOJA: &str = r"Q:\logs\loja";
const ESTOQUE: &str = r"Q:\logs\estoque";

/// Guarda o último quadro, desenhado como no modo sem placa de vídeo.
pub(super) struct Camera {
    pintor: Pintor,
    tamanho: [usize; 2],
}

impl Camera {
    pub fn ver(&mut self, ctx: &egui::Context, tamanho: egui::Vec2, saida: &FullOutput) {
        for (id, deltas) in &saida.textures_delta.set {
            deltas.iter().for_each(|d| self.pintor.receber(*id, d));
        }
        let pontos = saida.pixels_per_point;
        let formas = ctx.tessellate(saida.shapes.clone(), pontos);
        self.tamanho = [tamanho.x, tamanho.y].map(|t| (t * pontos).round() as usize);
        let fundo = ctx.global_style().visuals.panel_fill;
        self.pintor.pintar(self.tamanho, pontos, fundo, &formas);
        for id in &saida.textures_delta.free {
            self.pintor.liberar(*id);
        }
    }

    fn png(&self) -> Vec<u8> {
        let [largura, altura] = self.tamanho;
        let mut cru = Vec::with_capacity(altura * (largura * 3 + 1));
        for linha in self.pintor.pontos().chunks_exact(largura) {
            cru.push(0);
            for p in linha {
                cru.extend_from_slice(&p.to_be_bytes()[1..]);
            }
        }
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        zlib.write_all(&cru).unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut parte = |tipo: &[u8; 4], dados: &[u8]| {
            png.extend_from_slice(&(dados.len() as u32).to_be_bytes());
            let mut soma = flate2::Crc::new();
            soma.update(tipo);
            soma.update(dados);
            png.extend_from_slice(tipo);
            png.extend_from_slice(dados);
            png.extend_from_slice(&soma.sum().to_be_bytes());
        };
        let mut cabecalho = Vec::new();
        cabecalho.extend_from_slice(&(largura as u32).to_be_bytes());
        cabecalho.extend_from_slice(&(altura as u32).to_be_bytes());
        cabecalho.extend_from_slice(&[8, 2, 0, 0, 0]);
        parte(b"IHDR", &cabecalho);
        parte(b"IDAT", &zlib.finish().unwrap());
        parte(b"IEND", &[]);
        png
    }
}

impl Robo {
    /// Daqui em diante, com as letras do Windows.
    fn ligar_camera(&mut self) {
        self.ctx.set_fonts(crate::fontes());
        let do_windows = egui_system_font_provider::SystemFontProvider::new();
        self.ctx.add_font_provider(Arc::new(do_windows));
        self.ctx.set_pixels_per_point(ESCALA);
        // Um quadro novo traz as texturas inteiras.
        self.camera = Some(Camera {
            pintor: Pintor::default(),
            tamanho: [0; 2],
        });
        self.quadro(vec![]);
        self.quadro(vec![]);
    }

    pub(super) fn fotografar(&mut self, nome: &str) {
        if self.camera.is_none() {
            self.ligar_camera();
        }
        for _ in 0..30 {
            self.quadro(vec![]);
        }
        let pasta = std::env::var_os("RUSTNOTES_FOTOS").map(PathBuf::from);
        let pasta = pasta
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fotos"));
        std::fs::create_dir_all(&pasta).unwrap();
        let png = self.camera.as_ref().unwrap().png();
        std::fs::write(pasta.join(format!("{nome}.png")), png).unwrap();
    }
}

/// Um log inventado, com pouco mais de uma hora.
fn log_inventado(linhas: usize) -> String {
    let mut t = String::new();
    for i in 0..linhas {
        let s = i * 4000 / linhas;
        let nivel = match i % 41 {
            7 => "ERROR",
            19 | 30 => "WARN ",
            _ => "INFO ",
        };
        let texto = match i % 41 {
            7 => format!(
                "tempo esgotado ao falar com pagamentos (tentativa {})",
                i % 3 + 1
            ),
            19 | 30 => format!("resposta lenta: {} ms", 800 + i * 37 % 900),
            n if n % 4 == 0 => format!("pedido {} recebido", 48_000 + i),
            n if n % 4 == 1 => format!("pedido {} gravado em {} ms", 48_000 + i, 3 + i * 7 % 40),
            n if n % 4 == 2 => format!("fila com {} mensagens", i * 13 % 60),
            _ => format!("sessão {} renovada", 100 + i * 17 % 400),
        };
        let hora = format!("{:02}:{:02}:{:02}", 9 + s / 3600, s / 60 % 60, s % 60);
        t += &format!(
            "2026-01-02T{hora}.{:03}-0300 {nivel} {texto}\n",
            i * 137 % 1000
        );
    }
    t
}

/// Já com a barra de favoritos aberta.
fn cena(tema: &str) -> (tempfile::TempDir, Robo) {
    let pasta = tempfile::tempdir().unwrap();
    // O caminho aparece na janela: relativo, não mostra a pasta de quem gera as imagens.
    std::env::set_current_dir(pasta.path()).unwrap();
    std::fs::create_dir("logs").unwrap();
    let nomes = ["pedidos.2026-01-02.log", "pagamentos.2026-01-02.log"];
    let caminhos = nomes.map(|n| {
        let p = Path::new("logs").join(n);
        std::fs::write(&p, log_inventado(60_000)).unwrap();
        p
    });
    let f = |n: &str, c: &str, p: &str, m: &str| favorito(n, Some(c), p, m);
    let mut r = Cena::nova(
        &[
            categoria("Loja virtual", None),
            categoria("Pagamentos", Some("Loja virtual")),
            categoria("Estoque", None),
            Mudanca::Incluir(vec![
                f("Pedidos", "Loja virtual", LOJA, "pedidos.{data}.log"),
                f("Servidor", "Loja virtual", LOJA, "catalina.out"),
                f("Cartões", "Pagamentos", LOJA, "pagamentos.{data}.log"),
                f("Boletos", "Pagamentos", LOJA, "boletos.{data}.log"),
                f("Entradas", "Estoque", ESTOQUE, "entradas.{data}.log"),
            ]),
        ],
        &[(
            LOJA,
            Ok(&[
                "pedidos.2026-01-02.log",
                "pagamentos.2026-01-02.log",
                "boletos.2026-01-01.log",
                "catalina.out",
            ]),
        )],
    )
    .r;
    // Soltos fora da barra, os arquivos abrem.
    r.janela.painel.onde_soltou = Box::new(|_| Some(pos2(700.0, 400.0)));
    r.ligar_camera();
    r.clicar("Exibir");
    r.quadro(vec![]);
    r.no_menu("Tema", tema);
    r.soltar_arquivos(&caminhos);
    r.ate_mostrar("60.000 linhas");
    (pasta, r)
}

#[test]
#[ignore = "só gera imagens"]
fn fotografar() {
    for (tema, nome) in [("Claro", "claro"), ("Escuro", "escuro")] {
        let (_pasta, mut r) = cena(tema);
        r.clicar("Localizar");
        r.fotografar(&format!("menu-{nome}"));
        r.tecla(Key::Escape, Modifiers::NONE);
        r.no_menu("?", "Sobre o RustNotes");
        r.fotografar(&format!("sobre-{nome}"));
        let tamanho = std::mem::replace(&mut r.tamanho, vec2(480.0, 240.0));
        r.fotografar(&format!("sobre-pequena-{nome}"));
        r.tamanho = tamanho;
        r.quadro(vec![]);
        r.tecla(Key::Escape, Modifiers::NONE);
        r.filtrar("ERROR");
        r.tecla(Key::Enter, Modifiers::NONE);
        r.ate_mostrar("de 60.000 linhas");
        r.fotografar(&format!("filtro-{nome}"));
        r.tecla(Key::Escape, Modifiers::NONE);
        r.no_menu("Localizar", "Limpar filtros");
        r.no_menu("Favoritos", "Barra de favoritos");
        r.no_menu("Editar", "Permitir edição");
        r.ate("editar", |r| r.aba().escreve_agora());
        r.quadro(vec![]);
        r.tecla(Key::ArrowDown, Modifiers::NONE);
        r.digitar("anotação: a lentidão começou aqui");
        r.tecla(Key::Enter, Modifiers::NONE);
        r.tecla(Key::End, Modifiers::SHIFT);
        r.ate_mostrar("Alterações não salvas");
        r.fotografar(&format!("edicao-{nome}"));
        r.clicar("Editar");
        r.fotografar(&format!("menu-editar-{nome}"));
        r.tecla(Key::Escape, Modifiers::NONE);
        r.tecla(Key::W, Modifiers::CTRL);
        r.ate_mostrar("tem alterações");
        r.fotografar(&format!("salvar-{nome}"));
    }
}

#[test]
#[ignore = "só gera imagens"]
fn fotografar_os_niveis() {
    let niveis = [
        "Produção",
        "Região Sul",
        "Lojas de rua",
        "Loja 01",
        "Caixas",
        "Caixa rápido",
        "Turno da noite",
        "Impressoras",
        "Etiquetas",
        "O décimo nível",
    ];
    let mut mudancas = Vec::new();
    for (i, n) in niveis.iter().enumerate() {
        mudancas.push(categoria(n, i.checked_sub(1).map(|a| niveis[a])));
    }
    for i in 2..9 {
        mudancas.push(categoria(&format!("Loja 0{i}"), Some("Região Sul")));
    }
    let f = |n: &str, c: &str| favorito(n, Some(c), LOJA, "pedidos.{data}.log");
    mudancas.push(Mudanca::Incluir(vec![
        f("Pedidos da loja", "Loja 01"),
        f("No fundo", "O décimo nível"),
        f("Boletos", "Loja 02"),
    ]));
    mudancas.push(Mudanca::Recolher("Loja 02".into(), true));
    for (tema, nome) in [("Claro", "claro"), ("Escuro", "escuro")] {
        let mut r = Cena::nova(&mudancas, &[(LOJA, Ok(&[]))]).r;
        r.tamanho = vec2(1000.0, 620.0);
        r.ligar_camera();
        r.clicar("Exibir");
        r.quadro(vec![]);
        r.no_menu("Tema", tema);
        let sobre = r.onde("Loja 01").unwrap().center();
        r.quadro(vec![Event::PointerMoved(sobre)]);
        r.fotografar(&format!("niveis-{nome}"));
        let borda = r.janela.painel.area().right();
        r.arrastar(pos2(borda, 500.0), pos2(60.0, 500.0));
        r.fotografar(&format!("niveis-estreita-{nome}"));
        let em = r.onde("Loja 04").unwrap().center();
        for pressed in [true, false] {
            r.quadro(vec![
                Event::PointerMoved(em),
                Event::PointerButton {
                    pos: em,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        r.quadro(vec![]);
        r.clicar("Mover para");
        r.fotografar(&format!("niveis-mover-{nome}"));
        r.tecla(Key::Escape, Modifiers::NONE);
        r.tecla(Key::Escape, Modifiers::NONE);
        for pressed in [true, false] {
            r.quadro(vec![
                Event::PointerMoved(em),
                Event::PointerButton {
                    pos: em,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        r.quadro(vec![]);
        r.clicar("Agrupar com outras…");
        r.digitar("Lojas de bairro");
        r.clicar("Marcar todas");
        r.fotografar(&format!("niveis-agrupar-{nome}"));
    }
}
