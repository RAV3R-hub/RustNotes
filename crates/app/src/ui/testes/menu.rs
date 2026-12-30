//! O menu no alto da janela.

use std::sync::Mutex;

use super::*;
use crate::ui::menu::{RELATOS, REPOSITORIO};

const ALT: Modifiers = Modifiers::ALT;
const NADA: Modifiers = Modifiers::NONE;

impl Robo {
    fn evento_alt(&mut self, pressed: bool) {
        self.quadro(vec![Event::Key {
            key: Key::AltLeft,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: if pressed { ALT } else { NADA },
        }]);
    }

    fn alt(&mut self) {
        self.evento_alt(true);
        self.evento_alt(false);
        self.quadro(vec![]);
    }

    fn andar(&mut self, k: Key) {
        self.tecla(k, NADA);
        self.quadro(vec![]);
    }

    /// Os itens que estão na tela e podem ser usados: os cinza têm outra cor.
    fn mostra(&self, item: &str) -> bool {
        self.onde(item).is_some()
    }
}

#[test]
fn cada_menu_mostra_os_seus_itens_e_os_atalhos() {
    let mut r = curta();
    for (menu, itens) in [
        (
            "Arquivo",
            vec!["Abrir…", "Ctrl+O", "Extrair linhas filtradas…", "Sair"],
        ),
        ("Editar", vec!["Copiar", "Ctrl+C", "Selecionar tudo"]),
        (
            "Localizar",
            vec!["Buscar…", "Ctrl+F", "Filtrar linhas…", "Ir ao fim"],
        ),
        (
            "Exibir",
            vec!["Ao vivo", "Codificação", "Tema", "Próxima aba"],
        ),
        ("Favoritos", vec!["Barra de favoritos", "Nova categoria…"]),
        ("?", vec!["Sobre o RustNotes"]),
    ] {
        r.clicar(menu);
        r.quadro(vec![]);
        for i in itens {
            assert!(r.mostra(i), "{menu}: {i}");
        }
        r.tecla(Key::Escape, NADA);
        r.quadro(vec![]);
    }
    assert!(!r.mostra("Sobre o RustNotes"));
}

#[test]
fn sem_arquivo_so_ha_o_menu_e_os_itens_que_nao_servem_nao_fazem_nada() {
    let mut r = Robo::novo(None);
    assert!(!r.contem("Ao vivo"));
    r.no_menu("Localizar", "Ir para linha…");
    assert!(!r.contem("Cancelar"));
    r.tecla(Key::Escape, NADA);
    r.no_menu("Localizar", "Buscar…");
    assert!(!r.contem("Filtrar linhas:") && !r.aba().lateral);
}

#[test]
fn os_botoes_antigos_sairam() {
    let r = curta();
    for t in [
        "Abrir",
        "Ir para linha",
        "Tema",
        "★ Favoritos",
        "🔍 Buscar e filtrar",
    ] {
        assert!(!r.mostra(t), "{t}");
    }
    assert!(r.mostra("○ Ao vivo"), "é por ele que se retoma");
}

#[test]
fn copiar_e_selecionar_tudo_pelo_menu() {
    let mut r = curta();
    r.no_menu("Editar", "Copiar");
    r.tecla(Key::Escape, NADA);
    assert!(r.copiados.is_empty(), "não há nada selecionado");
    r.no_menu("Editar", "Selecionar tudo");
    r.no_menu("Editar", "Copiar");
    r.ate("copiar", |r| !r.copiados.is_empty());
    assert!(r.copiados[0].starts_with("linha 0") && r.copiados[0].contains("linha 4999"));
}

#[test]
fn alt_e_setas_andam_pelos_menus() {
    let mut r = curta();
    r.alt();
    r.andar(Key::ArrowRight);
    r.andar(Key::ArrowRight);
    assert!(!r.mostra("Buscar…"), "só o nome está escolhido");
    r.andar(Key::ArrowDown);
    r.quadro(vec![]);
    assert!(r.mostra("Buscar…"));
    // Com o menu aberto, as setas trocam de menu e o texto não rola.
    r.andar(Key::ArrowLeft);
    r.quadro(vec![]);
    assert!(r.mostra("Selecionar tudo") && !r.mostra("Buscar…"));
    r.andar(Key::ArrowRight);
    r.quadro(vec![]);
    for _ in 0..3 {
        r.andar(Key::ArrowDown);
    }
    assert_eq!(r.vista().topo, 0);
    r.andar(Key::Escape);
    r.quadro(vec![]);
    assert!(!r.mostra("Buscar…"));
    // Depois disso, as setas voltam ao texto.
    r.andar(Key::ArrowDown);
    r.ate("rolar", |r| r.vista().topo > 0);
}

#[test]
fn enter_escolhe_o_item_e_alt_mais_letra_abre() {
    let mut r = curta();
    r.tecla(Key::L, ALT);
    r.quadro(vec![]);
    r.quadro(vec![]);
    assert!(r.mostra("Buscar…"));
    r.andar(Key::Enter);
    r.quadro(vec![]);
    assert!(r.aba().lateral && r.aba().busca.tinha_foco);
    // A letra não vai para o campo que estava em uso.
    r.quadro(vec![
        Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ALT,
        },
        Event::Text("a".into()),
    ]);
    r.quadro(vec![]);
    assert!(r.mostra("Abrir…"));
    assert!(r.aba().busca.consulta.texto.is_empty());
}

#[test]
fn o_submenu_funciona_com_as_setas() {
    let mut r = curta();
    r.tecla(Key::X, ALT);
    for _ in 0..3 {
        r.quadro(vec![]);
    }
    let mut passos = 0;
    while !r.mostra("Seguir o Windows") {
        r.andar(Key::ArrowDown);
        r.quadro(vec![]);
        passos += 1;
        assert!(passos < 8, "{:?}", r.textos);
    }
    r.andar(Key::ArrowRight);
    r.quadro(vec![]);
    r.andar(Key::Enter);
    r.quadro(vec![]);
    assert_eq!(
        tema::escolhido(&r.ctx),
        rustnotes_core::preferencias::Tema::Claro
    );
    assert!(!r.mostra("Seguir o Windows") && !r.mostra("Próxima aba"));
}

#[test]
fn alt_com_outra_coisa_nao_abre_o_menu() {
    let mut r = curta();
    r.evento_alt(true);
    r.quadro(vec![Event::WindowFocused(false)]);
    r.evento_alt(false);
    r.andar(Key::ArrowDown);
    r.ate("rolar", |r| r.vista().topo > 0);
    // AltGr, dos teclados brasileiros, chega como Ctrl+Alt.
    r.tecla(Key::A, ALT | Modifiers::CTRL);
    r.quadro(vec![]);
    assert!(!r.mostra("Abrir…"));
}

#[test]
fn alt_de_novo_devolve_o_teclado() {
    let mut r = curta();
    r.alt();
    r.alt();
    r.andar(Key::ArrowDown);
    r.ate("rolar", |r| r.vista().topo > 0);
}

#[test]
fn sobre_diz_para_que_serve_e_so_abre_o_navegador_com_um_clique() {
    let mut r = Robo::novo(None);
    let abertos = Arc::new(Mutex::new(Vec::new()));
    let deles = abertos.clone();
    r.janela.sistema.abrir_link = Arc::new(move |l| deles.lock().unwrap().push(l));
    r.no_menu("?", "Sobre o RustNotes");
    r.ate_mostrar(concat!("RustNotes ", env!("CARGO_PKG_VERSION")));
    for t in [
        "abrir logs de vários gigabytes",
        "Extrair o resultado dos filtros",
        "comentário na página de Issues",
        "Software livre, sob a licença MIT",
        "Deixe uma estrela no GitHub!",
    ] {
        assert!(r.contem(t), "{t}");
    }
    assert!(!r.mostra("Página do projeto"));
    assert!(abertos.lock().unwrap().is_empty());
    r.clicar("Relatar no GitHub");
    r.clicar("Deixar uma estrela");
    assert_eq!(*abertos.lock().unwrap(), [RELATOS, REPOSITORIO]);
    r.tecla(Key::Escape, NADA);
    r.quadro(vec![]);
    assert!(!r.contem("Relatar no GitHub"));
}

#[test]
fn em_janela_pequena_o_sobre_rola_e_os_botoes_ficam() {
    let mut r = Robo::novo(None);
    // A menor que a janela aceita.
    r.tamanho = vec2(480.0, 240.0);
    r.no_menu("?", "Sobre o RustNotes");
    for _ in 0..30 {
        r.quadro(vec![]);
    }
    let tela = Rect::from_min_size(Pos2::ZERO, r.tamanho);
    let botoes = ["Deixar uma estrela", "Relatar no GitHub", "Fechar"];
    let conferir = |r: &Robo| {
        for b in botoes {
            let onde = r.onde(b).unwrap();
            assert!(tela.contains_rect(onde), "{b}: {onde:?}");
        }
    };
    let na_tela = |r: &Robo, parte: &str| {
        let mut com = r.textos.iter().filter(|t| t.0.contains(parte));
        com.any(|t| t.1.top() >= t.2.top() && t.1.bottom() <= t.2.bottom())
    };
    conferir(&r);
    assert!(na_tela(&r, "RustNotes 0") && !na_tela(&r, "Deixe uma estrela"));
    r.quadro(vec![Event::PointerMoved(tela.center())]);
    for _ in 0..200 {
        let roda = Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, -3.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: NADA,
        };
        r.quadro(vec![roda]);
    }
    assert!(na_tela(&r, "Deixe uma estrela"), "{:?}", r.textos);
    conferir(&r);
    r.clicar("Fechar");
    assert!(!r.contem("Fechar"));
}

/// Os outros testes desenham quadros a mais. O programa só desenha quando alguém pede.
#[test]
fn o_sobre_abre_inteiro_sem_mexer_no_mouse() {
    for tamanho in [vec2(1200.0, 800.0), vec2(480.0, 240.0)] {
        let mut r = Robo::novo(None);
        // Com outras letras, a altura muda e o defeito some.
        r.ctx.set_fonts(crate::fontes());
        let do_windows = egui_system_font_provider::SystemFontProvider::new();
        r.ctx.add_font_provider(Arc::new(do_windows));
        r.ctx.options_mut(|o| o.max_passes = 2.try_into().unwrap());
        r.ctx.all_styles_mut(|s| {
            s.animation_time = 0.0;
            s.visuals.text_cursor.blink = false;
        });
        r.tamanho = tamanho;
        r.clicar("?");
        let parar = |r: &mut Robo| {
            for _ in 0..50 {
                if !r.ctx.has_requested_repaint() {
                    return;
                }
                r.quadro(vec![]);
            }
            panic!("não para de desenhar");
        };
        parar(&mut r);
        let pos = r.onde("Sobre o RustNotes").unwrap().center();
        let botao = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: NADA,
        };
        r.quadro(vec![Event::PointerMoved(pos), botao(true), botao(false)]);
        parar(&mut r);
        let antes = r.textos.clone();
        assert!(r.mostra("Fechar"), "{tamanho:?}: {antes:?}");
        r.quadro(vec![]);
        assert_eq!(antes, r.textos, "{tamanho:?}: faltava um quadro");
    }
}

#[test]
fn o_icone_do_sobre_e_o_do_programa() {
    // Cada escala usa o desenho mais próximo, sem passar do maior.
    for (pontos, lado) in [(48.0, 48), (72.0, 128), (60.0, 64), (300.0, 128)] {
        let i = crate::icone::imagem(pontos).unwrap();
        assert_eq!(i.resolution(), [lado, lado]);
        assert_eq!(i.pixels()[0].a(), 0, "o canto é transparente");
        // De pé: o alto do R está no alto, e a perna sai para a direita embaixo.
        let claro = |x: f32, y: f32| {
            let n = |v: f32| (v / 256.0 * lado as f32) as usize;
            i[(n(x), n(y))].g() > 200
        };
        assert!(claro(130.0, 70.0) && !claro(190.0, 70.0));
        assert!(claro(178.0, 190.0) && !claro(130.0, 190.0));
    }
}

#[test]
fn sair_pede_para_fechar() {
    let mut r = Robo::novo(None);
    r.no_menu("Arquivo", "Sair");
    assert!(r.comandos.contains(&egui::ViewportCommand::Close));
}

#[test]
fn em_janela_estreita_o_menu_cabe() {
    let mut r = curta();
    r.tamanho = vec2(480.0, 240.0);
    r.quadro(vec![]);
    let ajuda = r.onde("?").unwrap();
    assert!(ajuda.right() < 480.0, "{ajuda:?}");
    r.clicar("Localizar");
    r.quadro(vec![]);
    assert!(r.onde("Buscar…").unwrap().right() <= 480.0);
    // O último item não cabe: aparece quando as setas chegam a ele.
    let na_tela = |r: &Robo| {
        let item = r.textos.iter().find(|t| t.0 == "Ir ao fim");
        item.is_some_and(|t| t.1.bottom() <= t.2.bottom().min(240.0))
    };
    assert!(!na_tela(&r));
    r.andar(Key::ArrowUp);
    for _ in 0..60 {
        r.quadro(vec![]);
    }
    assert!(na_tela(&r), "{:?}", r.textos);
}

#[test]
fn os_botoes_dos_favoritos_sao_grandes_e_alinhados() {
    let mut r = Robo::novo(None);
    r.no_menu("Favoritos", "Barra de favoritos");
    r.quadro(vec![]);
    let [mais, de_novo, fechar] = ["+", "⟳", "×"].map(|t| r.onde(t).unwrap().center());
    assert!((mais.y - de_novo.y).abs() < 2.0 && (de_novo.y - fechar.y).abs() < 2.0);
    let passo = de_novo.x - mais.x;
    assert!(
        passo >= 30.0 && (fechar.x - de_novo.x - passo).abs() < 1.0,
        "{passo}"
    );
}
