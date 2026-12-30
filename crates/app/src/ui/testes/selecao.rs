//! Selecionar e copiar, com o mouse e o teclado.

use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, io};

use rustnotes_core::copia::Faixa;
use rustnotes_core::document::Document;
use rustnotes_core::source::ByteSource;

use super::*;

pub(super) fn com_texto(texto: &str) -> (tempfile::NamedTempFile, Robo) {
    let mut arquivo = tempfile::NamedTempFile::new().unwrap();
    arquivo.write_all(texto.as_bytes()).unwrap();
    let r = Robo::novo(Some(arquivo.path()));
    (arquivo, r)
}

impl Robo {
    /// Entre os caracteres `n - 1` e `n` da linha que aparece como `linha`.
    pub(super) fn entre(&self, linha: &str, n: usize) -> Pos2 {
        let onde = self
            .onde(linha)
            .unwrap_or_else(|| panic!("sem {linha}: {:?}", self.textos));
        let largura = onde.width() / linha.chars().count() as f32;
        pos2(onde.left() + n as f32 * largura, onde.top() + 6.0)
    }

    pub(super) fn apertar(&mut self, pos: Pos2, modifiers: Modifiers) {
        // Longe do clique anterior, para não virar um clique duplo.
        self.quadros += 60;
        let botao = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        self.quadro(vec![
            Event::ModifiersChanged(modifiers),
            Event::PointerMoved(pos),
            botao(true),
        ]);
        self.quadro(vec![botao(false), Event::ModifiersChanged(Modifiers::NONE)]);
    }

    fn selecionado(&self) -> Option<Faixa> {
        self.aba().selecao.as_ref()?.faixa()
    }

    fn copiar(&mut self) -> String {
        self.copiados.clear();
        self.quadro(vec![Event::Copy]);
        self.ate("copiar", |r| !r.copiados.is_empty());
        assert_eq!(self.copiados.len(), 1);
        self.copiados.pop().unwrap()
    }
}

#[test]
fn arrastar_seleciona_e_ctrl_c_copia() {
    let (_a, mut r) = com_texto("primeira\r\nsegunda\x1B[0m\r\nterceira\r\n");
    r.ate_mostrar("terceira");
    r.quadro(vec![Event::Copy]);
    let (de, ate) = (r.entre("primeira", 3), r.entre("terceira", 5));
    r.arrastar(de, ate);
    assert_eq!(r.copiar(), "meira\r\nsegunda\x1B[0m\r\nterce");
    // Também de baixo para cima.
    r.arrastar(ate, de);
    assert_eq!(r.copiar(), "meira\r\nsegunda\x1B[0m\r\nterce");
    // Um clique comum desfaz a seleção, e não há o que copiar.
    r.apertar(ate, Modifiers::NONE);
    assert_eq!(r.selecionado(), None);
    r.quadro(vec![Event::Copy]);
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(2));
        r.quadro(vec![]);
    }
    assert!(r.copiados.is_empty());
}

#[test]
fn abaixo_da_ultima_linha_vai_ate_o_fim() {
    let (_a, mut r) = com_texto("um\ndois\nfim");
    r.ate_mostrar("fim");
    r.arrastar(r.entre("um", 1), pos2(200.0, 600.0));
    assert_eq!(r.copiar(), "m\ndois\nfim");
}

#[test]
fn duplo_clique_pega_a_palavra_e_triplo_a_linha() {
    let (_a, mut r) = com_texto("erro em banco_1: falha\noutra\n");
    r.ate_mostrar("banco_1");
    let pos = r.entre("erro em banco_1: falha", 10);
    r.clicar_em(pos);
    r.clicar_em(pos);
    assert_eq!(r.copiar(), "banco_1");
    r.quadros += 60;
    for _ in 0..3 {
        r.clicar_em(pos);
    }
    assert_eq!(r.copiar(), "erro em banco_1: falha\n");
}

#[test]
fn clicar_na_margem_pega_a_linha_e_shift_estende() {
    let (_a, mut r) = com_texto("um\ndois\ntrês\nquatro\n");
    r.ate_mostrar("4 linhas");
    r.apertar(r.onde("2").unwrap().center(), Modifiers::NONE);
    assert_eq!(r.copiar(), "dois\n");
    r.apertar(r.onde("4").unwrap().center(), Modifiers::SHIFT);
    assert_eq!(r.copiar(), "dois\ntrês\nquatro\n");
    // Para o outro lado, a linha do começo continua selecionada.
    r.apertar(r.onde("1").unwrap().center(), Modifiers::SHIFT);
    assert_eq!(r.copiar(), "um\ndois\n");
    // E a partir de um ponto no texto.
    r.apertar(r.entre("dois", 1), Modifiers::NONE);
    r.apertar(r.entre("quatro", 2), Modifiers::SHIFT);
    assert_eq!(r.copiar(), "ois\ntrês\nqu");
}

#[test]
fn margem_sem_numero_tambem_pega_a_linha() {
    let mut r = Robo::novo(Some(Path::new("rede")));
    r.ate_mostrar("linhas não numeradas");
    r.tecla(Key::End, Modifiers::CTRL);
    r.ate_mostrar("linha 4999");
    assert_eq!(r.vista().linhas[0].line, None);
    let y = r.entre("linha 4998", 0).y;
    let x = r.onde("…").unwrap().center().x;
    r.apertar(pos2(x, y), Modifiers::NONE);
    assert_eq!(r.copiar(), "linha 4998\n");
}

#[test]
fn shift_clique_longe_seleciona_o_que_nao_esta_na_tela() {
    let mut r = curta();
    r.apertar(r.entre("linha 2", 0), Modifiers::NONE);
    r.ir_para("4000");
    r.ate_mostrar("linha 3999");
    r.apertar(r.entre("linha 3999", 10), Modifiers::SHIFT);
    let esperado: Vec<String> = (2..4000).map(|n| format!("linha {n}")).collect();
    assert_eq!(r.copiar(), esperado.join("\n"));
}

#[test]
fn arrastar_para_fora_da_borda_rola() {
    let mut r = curta();
    let de = r.entre("linha 3", 0);
    r.quadro(vec![Event::PointerMoved(de)]);
    r.botao(de, true);
    let fora = pos2(de.x, ALTURA + 40.0);
    r.quadro(vec![Event::PointerMoved(pos2(de.x, 400.0))]);
    r.quadro(vec![Event::PointerMoved(fora)]);
    r.ate("rolar com o mouse parado", |r| {
        r.vista().linhas[0].text == "linha 300" || r.vista().topo > 3000
    });
    r.botao(fora, false);
    r.quadro(vec![]);
    let parou = r.vista().topo;
    let ultima = r.selecionado().unwrap().ate.linha;
    assert!(ultima > parou);
    // Depois de soltar, a tela não anda mais.
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(2));
        r.quadro(vec![]);
    }
    assert_eq!(r.selecionado().unwrap().ate.linha, ultima);
    assert!(r.vista().topo <= parou + 1000);
    assert!(r.copiar().starts_with("linha 3\nlinha 4\n"));
    // E de volta, até o começo.
    let de = pos2(de.x, 400.0);
    r.quadro(vec![Event::PointerMoved(de)]);
    r.botao(de, true);
    r.quadro(vec![Event::PointerMoved(pos2(de.x, 200.0))]);
    r.quadro(vec![Event::PointerMoved(pos2(de.x, 0.0))]);
    r.ate("voltar ao começo", |r| r.vista().topo == 0);
    r.quadro(vec![]);
    r.botao(pos2(de.x, 0.0), false);
    assert!(r.copiar().starts_with("linha 0\n") || r.copiar().contains("\nlinha 1\n"));
}

#[test]
fn arrastar_para_o_lado_rola_a_linha_longa() {
    let (_a, mut r) = com_texto(&format!("{}FIM\n", "x".repeat(1000)));
    r.ate_mostrar("xxx");
    let y = 100.0;
    let texto = r.textos.iter().find(|t| t.0.starts_with("xxx")).unwrap().1;
    let de = pos2(texto.left(), texto.top() + 6.0);
    r.quadro(vec![Event::PointerMoved(de)]);
    r.botao(de, true);
    r.quadro(vec![Event::PointerMoved(pos2(600.0, de.y))]);
    let fora = pos2(LARGURA + 300.0, de.y.max(y));
    r.quadro(vec![Event::PointerMoved(fora)]);
    r.ate_mostrar("FIM");
    r.quadro(vec![]);
    r.botao(fora, false);
    assert!(r.copiar().ends_with("xFIM"));
}

#[test]
fn ctrl_a_seleciona_tudo_mas_nao_nos_campos() {
    let mut r = curta();
    r.tecla(Key::A, Modifiers::CTRL);
    let tudo = r.copiar();
    assert!(tudo.starts_with("linha 0\nlinha 1\n") && tudo.ends_with("linha 4999\n"));
    // Durante uma cópia, Esc só a cancela.
    r.ate("terminar", |r| r.vista().copiando.is_none());
    r.tecla(Key::Escape, Modifiers::NONE);
    assert_eq!(r.selecionado(), None);
    // Com o cursor em um campo, os atalhos são dele.
    r.tecla(Key::F, Modifiers::CTRL);
    r.digitar("linha 77");
    r.tecla(Key::A, Modifiers::CTRL | Modifiers::COMMAND);
    assert_eq!(r.selecionado(), None);
    assert_eq!(r.copiar(), "linha 77");
    // Clicar no texto tira o cursor do campo.
    r.arrastar(r.entre("linha 5", 0), r.entre("linha 5", 7));
    assert_eq!(r.copiar(), "linha 5");
}

#[test]
fn com_filtro_copia_so_o_que_aparece() {
    let mut r = curta();
    r.tecla(Key::A, Modifiers::CTRL);
    r.filtrar("499");
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("15 linhas filtradas");
    // Tira o cursor do campo, sem desfazer a seleção.
    r.aba_mut().filtro.tinha_foco = false;
    r.ctx.memory_mut(|m| m.stop_text_input());
    let copiado = r.copiar();
    assert_eq!(copiado.lines().count(), 15);
    assert!(copiado.starts_with("linha 499\nlinha 1499\n"));
    r.arrastar(r.entre("linha 499", 6), r.entre("linha 2499", 10));
    assert_eq!(r.copiar(), "499\nlinha 1499\nlinha 2499");
}

#[test]
fn a_linha_longa_aparece_toda_marcada() {
    let longa = "abc ".repeat(20_000);
    let (_a, mut r) = com_texto(&format!("antes\n{longa}\ndepois\n"));
    r.ate_mostrar("3 linhas");
    let partes: Vec<Pos2> = r
        .textos
        .iter()
        .filter(|t| t.0 == "↳")
        .map(|t| t.1.center())
        .collect();
    assert_eq!(partes.len(), 3);
    r.apertar(partes[1], Modifiers::NONE);
    let marcados = r
        .aba()
        .selecao
        .as_ref()
        .unwrap()
        .marcados(&r.vista().linhas);
    let marcados: Vec<bool> = marcados.iter().map(Option::is_some).collect();
    assert_eq!(marcados, [false, true, true, true, true, false]);
    assert!(r.copiar() == format!("{longa}\n"));
}

#[test]
fn selecionar_pausa_o_modo_ao_vivo_e_a_selecao_nao_anda() {
    let (mut a, mut r) = com_texto(&"linha velha\n".repeat(200));
    r.tecla(Key::L, Modifiers::CTRL);
    r.ate("ligado", |r| r.onde("● Ao vivo").is_some());
    r.ate("ir ao fim", |r| r.vista().topo > 0);
    r.quadro(vec![]);
    // Só clicar não pausa.
    let pos = r.entre("linha velha", 3);
    r.apertar(pos, Modifiers::NONE);
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(2));
        r.quadro(vec![]);
    }
    assert_eq!(r.vista().ao_vivo, AoVivo::Ligado);
    r.arrastar(pos, pos + vec2(60.0, 90.0));
    r.ate_mostrar("● Ao vivo pausado");
    let antes = r.copiar();
    let topo = r.vista().topo;
    a.write_all("linha nova\n".repeat(300).as_bytes()).unwrap();
    r.ate_mostrar("300 linhas novas");
    assert_eq!(r.vista().topo, topo);
    assert_eq!(r.copiar(), antes);
    // Arrastar até o fim não retoma.
    let de = r.entre("linha velha", 3);
    r.quadro(vec![Event::PointerMoved(de)]);
    r.botao(de, true);
    r.quadro(vec![Event::PointerMoved(pos2(de.x, 400.0))]);
    let fora = pos2(de.x, ALTURA + 300.0);
    r.quadro(vec![Event::PointerMoved(fora)]);
    r.ate("chegar ao fim", |r| r.vista().topo == r.vista().topo_do_fim);
    r.botao(fora, false);
    r.quadro(vec![]);
    assert_eq!(r.vista().ao_vivo, AoVivo::Pausado);
    // O botão retoma, mesmo com algo selecionado.
    r.tecla(Key::L, Modifiers::CTRL);
    r.ate("ligado", |r| r.onde("● Ao vivo").is_some());
}

#[test]
fn acima_do_limite_avisa_e_nao_copia() {
    let (_a, mut r) = com_texto(&"0123456789abcde\n".repeat((17 << 20) / 16));
    r.ate_mostrar("0123456789abcde");
    r.tecla(Key::A, Modifiers::CTRL);
    r.quadro(vec![Event::Copy]);
    r.ate_mostrar("A seleção passa de 8,0 MB. Nada foi copiado");
    assert!(r.copiados.is_empty());
}

#[test]
fn copia_grande_avisa_que_terminou_e_nul_tambem() {
    let (_a, mut r) = com_texto(&"0123456789abcde\n".repeat((2 << 20) / 16));
    r.ate_mostrar("0123456789abcde");
    r.tecla(Key::A, Modifiers::CTRL);
    assert_eq!(r.copiar().len(), 2 << 20);
    r.ate_mostrar("Seleção copiada (2,0 MB).");
    let (_a, mut r) = com_texto("a\0\0b\n");
    r.ate_mostrar("a··b");
    r.tecla(Key::A, Modifiers::CTRL);
    assert_eq!(r.copiar(), "a  b\n");
    r.ate_mostrar("2 caracteres nulos viraram espaços");
}

#[test]
fn arquivo_reescrito_nao_e_copiado_e_recarregar_desfaz_a_selecao() {
    let (a, mut r) = com_texto("um\ndois\n");
    r.ate_mostrar("dois");
    r.arrastar(r.entre("um", 0), r.entre("dois", 4));
    // Sem truncar pelo mesmo acesso: outro programa reescreveu.
    fs::write(a.path(), "XX\nYYYY\n").unwrap();
    r.quadro(vec![Event::Copy]);
    r.ate_mostrar("O arquivo foi reescrito no disco. Nada foi copiado");
    assert!(r.copiados.is_empty());
    r.ate_mostrar("O arquivo mudou no disco.");
    r.clicar("Recarregar");
    r.ate("recarregar", |r| r.selecionado().is_none());
    r.ate_mostrar("YYYY");
}

#[test]
fn log_que_girou_ainda_pode_ser_copiado() {
    let pasta = tempfile::tempdir().unwrap();
    let log = pasta.path().join("a.log");
    fs::write(&log, "velho 1\nvelho 2\n").unwrap();
    let mut r = Robo::novo(Some(&log));
    r.ate_mostrar("velho 2");
    fs::rename(&log, pasta.path().join("a.1")).unwrap();
    fs::write(&log, "novo\n").unwrap();
    r.ate_mostrar("O arquivo mudou no disco.");
    r.quadro(vec![]);
    r.arrastar(r.entre("velho 1", 0), r.entre("velho 2", 7));
    assert_eq!(r.copiar(), "velho 1\nvelho 2");
}

#[test]
fn trocar_a_codificacao_ou_o_arquivo_desfaz_a_selecao() {
    let (_a, mut r) = com_texto("um\ndois\n");
    r.ate_mostrar("dois");
    r.tecla(Key::A, Modifiers::CTRL);
    assert!(r.selecionado().is_some());
    r.aba()
        .leitura
        .pedir(Pedido::Codificacao(TextEncoding::Windows1252));
    r.ate("desfazer", |r| r.selecionado().is_none());
    r.tecla(Key::A, Modifiers::CTRL);
    let (outro, _) = com_texto("três\n");
    r.aba().leitura.pedir(Pedido::Abrir(outro.path().into()));
    r.ate("desfazer", |r| r.selecionado().is_none());
}

#[test]
fn tabulacao_e_rolagem_horizontal_nao_deslocam_a_selecao() {
    let (_a, mut r) = com_texto(&format!("a\tbcdef{}\n", "-".repeat(300)));
    r.ate_mostrar("a   bcdef");
    let achar = |r: &Robo| {
        let t = r.textos.iter().find(|t| t.0.ends_with("---")).unwrap();
        (
            t.1.left(),
            t.1.top() + 6.0,
            t.1.width() / t.0.chars().count() as f32,
        )
    };
    let (x, y, largura) = achar(&r);
    r.arrastar(pos2(x + 4.0 * largura, y), pos2(x + 7.0 * largura, y));
    assert_eq!(r.copiar(), "bcd");
    r.tecla(Key::ArrowRight, Modifiers::NONE);
    r.ate("rolar para o lado", |r| r.aba().coluna == 4);
    r.quadro(vec![]);
    let (x, y, largura) = achar(&r);
    r.arrastar(pos2(x + largura, y), pos2(x + 9.0 * largura, y));
    assert_eq!(r.copiar(), "cdef----");
}

/// Um arquivo que o teste pode prender ou reescrever.
#[derive(Default)]
struct Controlada {
    presa: AtomicBool,
    reescrita: AtomicBool,
}

const TAMANHO: u64 = 8 << 20;

impl ByteSource for Controlada {
    fn len(&self) -> io::Result<u64> {
        Ok(TAMANHO)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let t = Instant::now();
        // O começo nunca fica preso: é ele que mostra se o arquivo foi reescrito.
        while offset >= 1 << 20 && self.presa.load(Ordering::Relaxed) {
            if t.elapsed() > Duration::from_secs(20) {
                return Err(io::Error::other("ninguém soltou"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let texto = if self.reescrita.load(Ordering::Relaxed) {
            b"outro  \n"
        } else {
            b"0123456\n"
        };
        let n = buf.len().min((TAMANHO - offset) as usize);
        for (i, b) in buf[..n].iter_mut().enumerate() {
            *b = texto[(offset as usize + i) % 8];
        }
        Ok(n)
    }
}

fn controlada() -> (Arc<Controlada>, Robo) {
    let fonte = Arc::new(Controlada::default());
    let f = fonte.clone();
    let leitura = Leitura::iniciar_com(move |_| Document::from_source(f.clone(), None), || {});
    let mut r = Robo::com_leitura(leitura, Some(Path::new("controlada")));
    r.ate_mostrar("1.048.576 linhas");
    (fonte, r)
}

#[test]
fn arquivo_reescrito_durante_a_copia_e_descartado() {
    let (fonte, mut r) = controlada();
    r.tecla(Key::A, Modifiers::CTRL);
    fonte.presa.store(true, Ordering::Relaxed);
    r.quadro(vec![Event::Copy]);
    r.ate_mostrar("Copiando: ");
    fonte.reescrita.store(true, Ordering::Relaxed);
    fonte.presa.store(false, Ordering::Relaxed);
    r.ate_mostrar("O arquivo foi reescrito no disco. Nada foi copiado");
    assert!(r.copiados.is_empty());
}

#[test]
fn esc_e_o_botao_cancelam_a_copia() {
    let (fonte, mut r) = controlada();
    for pelo_botao in [false, true] {
        r.tecla(Key::A, Modifiers::CTRL);
        fonte.presa.store(true, Ordering::Relaxed);
        r.quadro(vec![Event::Copy]);
        r.ate_mostrar("Copiando: ");
        if pelo_botao {
            r.clicar("Cancelar");
        } else {
            r.tecla(Key::Escape, Modifiers::NONE);
        }
        fonte.presa.store(false, Ordering::Relaxed);
        r.ate("cancelar", |r| r.vista().copiando.is_none());
        r.quadro(vec![]);
        assert!(r.copiados.is_empty());
        assert!(r.selecionado().is_some(), "a seleção continua");
    }
}

#[test]
fn pedido_sobre_uma_tela_antiga_e_ignorado() {
    let mut r = curta();
    r.tecla(Key::A, Modifiers::CTRL);
    let (faixa, antiga) = (r.selecionado().unwrap(), r.vista().versao);
    let leitura = &r.aba().leitura;
    leitura.pedir(Pedido::Codificacao(TextEncoding::Windows1252));
    leitura.pedir(Pedido::Copiar(faixa, antiga));
    r.ate("trocar", |r| r.vista().versao != antiga);
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(2));
        r.quadro(vec![]);
    }
    assert!(r.copiados.is_empty());
}

/// Com o disco lento, as rolagens não se acumulam: a tela pararia muito depois do mouse.
#[test]
fn soltar_o_mouse_para_a_rolagem_mesmo_com_disco_lento() {
    let (fonte, mut r) = controlada();
    r.ir_para("500000");
    r.ate("ir", |r| r.vista().linhas[0].line == Some(499_999));
    r.quadro(vec![]);
    let topo = r.vista().topo;
    // Longe do que o cache guardou.
    fonte.presa.store(true, Ordering::Relaxed);
    r.aba().navegar(Nav::Fraction(0.9));
    let de = pos2(400.0, 300.0);
    r.quadro(vec![Event::PointerMoved(de)]);
    r.botao(de, true);
    r.quadro(vec![Event::PointerMoved(pos2(400.0, 400.0))]);
    let fora = pos2(400.0, ALTURA + 300.0);
    for _ in 0..120 {
        r.quadro(vec![Event::PointerMoved(fora)]);
    }
    assert_eq!(r.vista().topo, topo, "o disco ainda está preso");
    r.botao(fora, false);
    fonte.presa.store(false, Ordering::Relaxed);
    r.ate("chegar", |r| r.vista().topo > topo);
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(2));
        r.quadro(vec![]);
    }
    let previsto = (r.vista().topo_do_fim as f64 * 0.9) as u64;
    let alem = (r.vista().topo - previsto) / 8;
    assert!(alem < 20, "rolou {alem} linhas depois de soltar");
}
