//! A barra lateral da busca e do filtro.

use super::*;

const TITULO: &str = "Filtrar linhas";
const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::CTRL
};

impl Robo {
    fn com_filtro_e_barra_fechada() -> Self {
        let mut r = curta();
        r.filtrar("77");
        r.ate_mostrar("95 linhas filtradas");
        r.tecla(Key::Escape, Modifiers::NONE);
        assert!(!r.contem(TITULO));
        r
    }
}

#[test]
fn comeca_fechada_e_o_menu_abre_na_busca() {
    let mut r = curta();
    assert!(!r.contem(TITULO));
    let antes = r.onde("linha 0").unwrap();
    r.no_menu("Localizar", "Buscar…");
    r.ate_mostrar(TITULO);
    assert_eq!(r.onde("linha 0").unwrap(), antes, "o texto não se move");
    r.digitar("linha 49");
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate("busca", |r| r.linha_atual().as_deref() == Some("linha 49"));
}

#[test]
fn ctrl_f_fecha_so_quando_o_cursor_ja_esta_na_busca() {
    let mut r = curta();
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![]);
    assert!(r.contem(TITULO) && r.aba().busca.tinha_foco);
    r.tecla(Key::F, CTRL_SHIFT);
    r.quadro(vec![]);
    assert!(r.aba().filtro.tinha_foco);
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![]);
    assert!(r.contem(TITULO) && r.aba().busca.tinha_foco);
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![]);
    assert!(!r.contem(TITULO) && !r.aba().busca.tinha_foco);
}

#[test]
fn esc_fecha_mantem_os_termos_e_devolve_o_teclado() {
    let mut r = curta();
    r.buscar("linha 49");
    r.ate("destaque", |r| r.destacados == ["linha 49"]);
    r.tecla(Key::Escape, Modifiers::NONE);
    r.quadro(vec![]);
    assert!(!r.contem(TITULO));
    assert_eq!(r.destacados, ["linha 49"]);
    assert!(
        r.contem("111 linhas encontradas"),
        "a contagem fica à vista"
    );
    r.tecla(F3, Modifiers::NONE);
    r.ate("F3", |r| r.linha_atual().as_deref() == Some("linha 490"));
    r.tecla(Key::Home, Modifiers::CTRL);
    r.ate("teclado no texto", |r| r.vista().topo == 0);
    // Ao abrir de novo, o termo está lá, selecionado para ser trocado.
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![]);
    assert!(r.onde("linha 49").is_some());
    r.digitar("linha 20");
    assert_eq!(r.aba().busca.consulta.texto, "linha 20");
}

#[test]
fn filtro_continua_com_a_barra_fechada_e_o_selo_o_desliga() {
    let mut r = Robo::com_filtro_e_barra_fechada();
    assert!(r.onde("Filtro: 77").is_some());
    r.ate_mostrar("95 de 5.000 linhas");
    assert!(r.onde("linha 78").is_none());
    r.clicar_no("×", 1);
    r.ate("sem filtro", |r| r.vista().filtro.is_none());
    r.ate("selo some", |r| !r.contem("Filtro: 77"));
    assert!(r.aba().filtro.consulta.texto.is_empty());
    r.ate_mostrar("linha 78");
}

#[test]
fn clicar_no_selo_abre_no_filtro() {
    let mut r = Robo::com_filtro_e_barra_fechada();
    r.clicar("Filtro: 77");
    r.quadro(vec![]);
    assert!(r.contem(TITULO) && r.aba().filtro.tinha_foco);
    assert!(r.vista().filtro.is_some());
}

#[test]
fn fechar_antes_de_o_filtro_ser_enviado_nao_o_perde() {
    let mut r = curta();
    r.filtrar("77");
    r.tecla(Key::Escape, Modifiers::NONE);
    assert!(r.vista().filtro.is_none(), "ainda não passaram 300 ms");
    r.ate_mostrar("95 de 5.000 linhas");
}

#[test]
fn o_selo_mostra_o_filtro_que_vale() {
    let mut r = curta();
    r.filtrar("77");
    r.ate_mostrar("Filtro: 77");
    r.clicar_no(".*", 1);
    r.tecla(Key::F, CTRL_SHIFT);
    r.digitar("(");
    r.ate_mostrar("Regex inválida");
    assert!(r.contem("Filtro: 77"));

    let mut r = da_rede();
    r.filtrar("linha 499");
    r.ate_mostrar("Tecle Enter para filtrar.");
    r.tecla(Key::Escape, Modifiers::NONE);
    std::thread::sleep(ESPERA_DO_FILTRO * 2);
    r.quadro(vec![]);
    assert!(!r.contem("Filtro:"), "pela rede, espera Enter");
}

#[test]
fn termo_longo_e_cortado_no_selo() {
    let mut r = curta();
    r.filtrar(&"ç".repeat(200));
    r.ate_mostrar("Filtro: ");
    let selo = r.textos.iter().find(|t| t.0.starts_with("Filtro: "));
    let selo = &selo.unwrap().0;
    assert!(selo.chars().count() < 40 && selo.ends_with('…'), "{selo}");
}

#[test]
fn botoes_de_limpar_e_de_fechar() {
    let mut r = curta();
    r.buscar("linha 49");
    r.ate("destaque", |r| !r.destacados.is_empty());
    r.clicar("Limpar busca");
    r.ate("sem busca", |r| {
        r.vista().busca.is_none() && r.destacados.is_empty()
    });
    r.filtrar("77");
    r.ate_mostrar("95 linhas filtradas");
    r.clicar("Limpar filtros");
    r.ate("sem filtro", |r| r.vista().filtro.is_none());
    assert!(r.contem(TITULO));
    r.ate("selo some", |r| !r.contem("Filtro:"));
    r.clicar_no("×", 1);
    assert!(!r.contem(TITULO));
}

#[test]
fn largura_ajustavel_e_lembrada() {
    let mut r = curta();
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![]);
    let x = |r: &Robo| r.onde(TITULO).unwrap().left();
    let antes = x(&r);
    // Do lado de dentro: do outro fica a barra de rolagem do texto.
    let borda = LARGURA - 320.0 + 3.0;
    r.arrastar(pos2(borda, 400.0), pos2(borda - 100.0, 400.0));
    let depois = x(&r);
    assert!((antes - depois - 100.0).abs() < 5.0, "{antes} {depois}");
    r.tecla(Key::Escape, Modifiers::NONE);
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![]);
    assert_eq!(x(&r), depois);
    // Nem fina demais, nem maior que metade da janela.
    r.arrastar(pos2(borda - 100.0, 400.0), pos2(LARGURA - 5.0, 400.0));
    assert!(x(&r) < LARGURA - 240.0);
    let borda = x(&r) - 12.0;
    r.arrastar(pos2(borda, 400.0), pos2(5.0, 400.0));
    assert!(x(&r) >= LARGURA / 2.0);
}

#[test]
fn em_janela_estreita_tudo_continua_ao_alcance() {
    let mut r = curta();
    r.tamanho = vec2(480.0, 240.0);
    r.filtrar("77");
    r.ate_mostrar("Filtro: 77");
    r.quadro(vec![]);
    for t in ["Arquivo", "?", "○ Ao vivo", "Filtro: 77", "UTF-8", "×"] {
        let onde = r.onde(t).unwrap_or_else(|| panic!("{t}: {:?}", r.textos));
        assert!(onde.left() >= 0.0 && onde.right() <= 480.0, "{t} {onde:?}");
    }
    let (vivo, selo) = (r.onde("○ Ao vivo").unwrap(), r.onde("Filtro: 77").unwrap());
    assert!(vivo.right() < selo.left());
}

#[test]
fn a_barra_espera_enquanto_a_lista_do_pacote_esta_na_tela() {
    let pasta = tempfile::tempdir().unwrap();
    let texto = linhas_de(10);
    let p = zip(pasta.path(), &[("a.log", &texto), ("b.log", &texto)]);
    let mut r = Robo::no_pacote(&p);
    r.tecla(Key::F, Modifiers::CTRL);
    r.quadro(vec![]);
    assert!(!r.contem(TITULO));
}

#[test]
fn sem_mensagens_o_texto_comeca_logo_abaixo_da_barra() {
    let mut r = curta();
    let topo = |r: &Robo| r.onde("linha 0").unwrap().top();
    let antes = topo(&r);
    // O menu, as abas e a barra com o estado.
    assert!(antes < 104.0, "{antes}");
    r.ir_para("9000");
    r.ate_mostrar("O arquivo tem 5.000 linhas.");
    assert!(topo(&r) > antes);
    r.clicar("Fechar");
    r.ate("aviso fechado", |r| topo(r) == antes);
}
