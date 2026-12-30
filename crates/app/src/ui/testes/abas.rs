//! Vários arquivos na mesma janela.

use super::*;

const CTRL: Modifiers = Modifiers::CTRL;

/// Arquivos com nomes próprios e linhas como `um 0`, `um 1`…
fn arquivos(nomes: &[&str]) -> (tempfile::TempDir, Vec<PathBuf>) {
    let pasta = tempfile::tempdir().unwrap();
    let gravar = |nome: &&str| {
        let caminho = pasta.path().join(format!("{nome}.log"));
        let texto: String = (0..1000).map(|i| format!("{nome} {i}\n")).collect();
        std::fs::write(&caminho, texto).unwrap();
        caminho
    };
    let caminhos = nomes.iter().map(gravar).collect();
    (pasta, caminhos)
}

fn vazio() -> Robo {
    let leitura = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
    Robo::com_leitura(leitura, None)
}

fn com_abas(nomes: &[&str]) -> (tempfile::TempDir, Vec<PathBuf>, Robo) {
    let (pasta, caminhos) = arquivos(nomes);
    let mut r = vazio();
    r.soltar_arquivos(&caminhos);
    r.ate_mostrar(&format!("{} 0", nomes.last().unwrap()));
    (pasta, caminhos, r)
}

impl Robo {
    fn nomes(&self) -> Vec<String> {
        let nome = |a: &Aba| a.nome(&a.leitura.tela());
        self.janela.abas.iter().map(nome).collect()
    }

    fn trocar(&mut self, mais: Modifiers) {
        self.tecla(Key::Tab, CTRL | mais);
    }

    fn botao_do_meio(&mut self, texto: &str) {
        let pos = self.onde(texto).unwrap().center();
        self.quadro(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.quadro(vec![Event::PointerButton {
                pos,
                button: PointerButton::Middle,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
    }
}

#[test]
fn cada_arquivo_ganha_uma_aba_e_o_ultimo_aparece() {
    let mut r = vazio();
    assert!(
        !r.contem("Nova aba"),
        "uma janela vazia não precisa de abas"
    );
    let (_pasta, caminhos) = arquivos(&["um", "dois", "três"]);
    r.soltar_arquivos(&caminhos);
    r.ate_mostrar("três 0");
    assert_eq!(r.nomes(), ["um.log", "dois.log", "três.log"]);
    assert!(
        ["um.log", "dois.log", "três.log"]
            .iter()
            .all(|n| r.contem(n))
    );
    assert_eq!(r.janela.ativa, 2);
    assert_eq!(r.janela.titulo, "RustNotes - três.log");
    // As outras já abriram, sem aparecer.
    r.ate("abrir as outras", |r| {
        r.janela
            .abas
            .iter()
            .all(|a| a.leitura.tela().vista.is_some())
    });
    r.clicar("um.log");
    r.ate_mostrar("um 0");
    assert!(!r.contem("três 0"));
    assert_eq!(r.janela.titulo, "RustNotes - um.log");
}

#[test]
fn ctrl_tab_segue_a_ordem_e_da_a_volta() {
    let (_pasta, _, mut r) = com_abas(&["um", "dois", "três"]);
    for (mais, esperada) in [
        (Modifiers::NONE, 0),
        (Modifiers::NONE, 1),
        (Modifiers::SHIFT, 0),
        (Modifiers::SHIFT, 2),
    ] {
        r.trocar(mais);
        assert_eq!(r.janela.ativa, esperada);
    }
}

#[test]
fn nada_passa_de_uma_aba_para_outra() {
    let (_pasta, _, mut r) = com_abas(&["um", "dois"]);
    r.filtrar("5");
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("271 de 1.000 linhas");
    r.buscar("55");
    r.ate("achar", |r| r.linha_atual().as_deref() == Some("dois 55"));
    r.tecla(Key::Escape, Modifiers::NONE);
    r.tecla(Key::A, CTRL);
    r.tecla(Key::PageDown, Modifiers::NONE);
    r.ate("rolar", |r| r.vista().topo > 0);
    let topo = r.vista().topo;
    r.tecla(Key::L, CTRL);
    r.ate("ao vivo", |r| r.vista().ao_vivo != AoVivo::Desligado);
    r.tecla(Key::PageUp, Modifiers::NONE);
    r.ate("pausar", |r| r.vista().ao_vivo == AoVivo::Pausado);

    r.trocar(Modifiers::NONE);
    r.ate_mostrar("um 0");
    let (v, a) = (r.vista(), r.aba());
    assert!(v.filtro.is_none() && v.busca.is_none() && v.atual.is_none());
    assert_eq!((v.topo, v.ao_vivo), (0, AoVivo::Desligado));
    assert!(a.selecao.is_none());
    assert!(a.busca.consulta.texto.is_empty() && a.filtro.consulta.texto.is_empty());
    assert!(!r.contem("Filtro: 5"));
    r.filtrar("99");
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("19 de 1.000 linhas");

    r.trocar(Modifiers::NONE);
    r.ate_mostrar("Filtro: 5");
    let (v, a) = (r.vista(), r.aba());
    assert_eq!(v.ao_vivo, AoVivo::Pausado);
    assert!(topo > 0 && v.filtro.as_ref().unwrap().total == 271);
    assert!(a.selecao.is_some());
    assert_eq!(a.busca.consulta.texto, "55");
    assert_eq!(a.filtro.consulta.texto, "5");
}

#[test]
fn a_barra_lateral_e_da_janela_e_o_cursor_nao_vai_junto() {
    let (_pasta, _, mut r) = com_abas(&["um", "dois"]);
    r.tecla(Key::F, CTRL);
    r.digitar("do dois");
    r.trocar(Modifiers::NONE);
    r.digitar("perdido");
    assert!(r.contem("Filtrar linhas"), "a barra continua aberta");
    assert!(r.aba().busca.consulta.texto.is_empty());
    r.trocar(Modifiers::NONE);
    assert_eq!(r.aba().busca.consulta.texto, "do dois");
    // Fechar a aba também não fecha a barra.
    r.tecla(Key::W, CTRL);
    assert!(r.contem("Filtrar linhas"));
}

#[test]
fn o_filtro_recem_digitado_vale_mesmo_trocando_de_aba() {
    let (_pasta, _, mut r) = com_abas(&["um", "dois"]);
    r.filtrar("99");
    r.trocar(Modifiers::NONE);
    r.ate("filtrar oculta", |r| {
        let t = r.janela.abas[1].leitura.tela();
        t.resumo.feito.is_none()
    });
    r.trocar(Modifiers::NONE);
    r.ate_mostrar("19 de 1.000 linhas");
}

#[test]
fn fechar_leva_a_vizinha_e_a_ultima_deixa_a_janela_vazia() {
    let (_pasta, _, mut r) = com_abas(&["um", "dois", "três", "quatro"]);
    r.botao_do_meio("dois.log");
    assert_eq!(r.nomes(), ["um.log", "três.log", "quatro.log"]);
    assert_eq!(r.janela.ativa, 2, "a ativa continua a mesma");
    r.clicar("três.log");
    r.clicar("×");
    assert_eq!(r.nomes(), ["um.log", "quatro.log"]);
    r.ate_mostrar("quatro 0");
    // Segurar a tecla fecha só uma.
    let tecla = |repeat| Event::Key {
        key: Key::W,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: CTRL,
    };
    r.quadro(vec![tecla(false)]);
    for _ in 0..5 {
        r.quadro(vec![tecla(true)]);
    }
    assert_eq!(r.nomes(), ["um.log"]);
    r.quadro(vec![Event::Key {
        key: Key::W,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: CTRL,
    }]);
    r.tecla(Key::W, CTRL);
    r.ate_mostrar("Abra um arquivo com Ctrl+O");
    assert_eq!(r.nomes(), ["Nova aba"]);
    assert_eq!(r.janela.titulo, "RustNotes");
}

#[test]
fn arquivo_ja_aberto_leva_a_aba_dele() {
    let (_pasta, caminhos, mut r) = com_abas(&["um", "dois"]);
    let maiusculo = caminhos[0].to_str().unwrap().to_uppercase();
    r.soltar_arquivos(&[maiusculo.into()]);
    assert_eq!((r.janela.abas.len(), r.janela.ativa), (2, 0));
    // O mesmo vale dentro de um só pedido.
    r.soltar_arquivos(&[caminhos[1].clone(), caminhos[1].clone()]);
    assert_eq!((r.janela.abas.len(), r.janela.ativa), (2, 1));
}

#[test]
fn falha_ao_abrir_so_afeta_a_aba_dela() {
    let (pasta, caminhos) = arquivos(&["um"]);
    let faltando = pasta.path().join("faltando.log");
    let mut r = vazio();
    r.soltar_arquivos(&[caminhos[0].clone(), faltando.clone()]);
    r.ate_mostrar("Não foi possível abrir");
    r.trocar(Modifiers::NONE);
    r.ate_mostrar("um 0");
    assert!(!r.contem("Não foi possível"));
    r.ate("sinal", |r| r.onde("!").is_some());
    std::fs::write(&faltando, "chegou").unwrap();
    r.trocar(Modifiers::NONE);
    r.clicar("Tentar de novo");
    r.ate_mostrar("chegou");
    // Outra falha, agora fechada.
    r.soltar_arquivos(&[pasta.path().join("nunca.log")]);
    r.ate_mostrar("Não foi possível abrir");
    r.clicar("Fechar");
    assert_eq!(r.nomes(), ["um.log", "faltando.log"]);
}

#[test]
fn muitos_arquivos_so_com_confirmacao() {
    let nomes: Vec<String> = (0..21).map(|i| format!("a{i}")).collect();
    let nomes: Vec<&str> = nomes.iter().map(String::as_str).collect();
    let (_pasta, caminhos) = arquivos(&nomes);
    let mut r = vazio();
    r.soltar_arquivos(&caminhos);
    r.ate_mostrar("São 21 arquivos");
    r.clicar("Cancelar");
    assert_eq!(r.nomes(), ["Nova aba"]);
    r.soltar_arquivos(&caminhos);
    r.clicar("Abrir todos");
    assert_eq!(r.janela.abas.len(), 21);
    r.ate_mostrar("a20 0");
    // A ativa está à vista, mesmo que nem todas caibam.
    r.ate("rolar a faixa", |r| {
        r.onde("a20.log").is_some_and(|o| o.right() < LARGURA)
    });
}

#[test]
fn aba_oculta_conta_as_linhas_novas() {
    let (_pasta, caminhos, mut r) = com_abas(&["um", "dois"]);
    r.tecla(Key::L, CTRL);
    r.ate("ao vivo", |r| r.vista().ao_vivo == AoVivo::Ligado);
    r.trocar(Modifiers::NONE);
    r.ate_mostrar("um 0");
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&caminhos[1])
        .unwrap();
    f.write_all("nova\n".repeat(312).as_bytes()).unwrap();
    r.ate_mostrar("+312");
    r.trocar(Modifiers::NONE);
    r.ate_mostrar("nova");
    r.trocar(Modifiers::NONE);
    r.ate("sinal some", |r| !r.contem("+312"));
}

#[test]
fn arrastar_muda_a_ordem_e_ctrl_tab_acompanha() {
    let (_pasta, _, mut r) = com_abas(&["um", "dois", "três"]);
    let meio = |r: &Robo, nome: &str| r.onde(nome).unwrap().center();
    r.arrastar(meio(&r, "um.log"), meio(&r, "três.log"));
    assert_eq!(r.nomes(), ["dois.log", "três.log", "um.log"]);
    assert_eq!(r.janela.ativa, 2, "quem foi arrastada fica ativa");
    r.ate_mostrar("um 0");
    r.trocar(Modifiers::NONE);
    r.ate_mostrar("dois 0");
    // Soltar fora da faixa leva à ponta.
    r.arrastar(meio(&r, "três.log"), pos2(-50.0, 300.0));
    assert_eq!(r.nomes(), ["três.log", "dois.log", "um.log"]);
    // Um clique não move nada.
    r.clicar("um.log");
    assert_eq!(r.nomes(), ["três.log", "dois.log", "um.log"]);
}

#[test]
fn ctrl_e_um_numero_vao_direto_a_aba() {
    let nomes: Vec<String> = (1..=11).map(|i| format!("a{i}")).collect();
    let nomes: Vec<&str> = nomes.iter().map(String::as_str).collect();
    let (_pasta, _, mut r) = com_abas(&nomes);
    for (tecla, esperada) in [
        (Key::Num1, 0),
        (Key::Num8, 7),
        (Key::Num9, 10),
        (Key::Num2, 1),
    ] {
        r.tecla(tecla, CTRL);
        assert_eq!(r.janela.ativa, esperada);
    }
    let (_pasta, _, mut r) = com_abas(&["um", "dois"]);
    r.tecla(Key::Num5, CTRL);
    assert_eq!(r.janela.ativa, 1, "não há quinta aba");
}

#[test]
fn nomes_repetidos_mostram_a_pasta() {
    let pasta = tempfile::tempdir().unwrap();
    let mut caminhos = Vec::new();
    for p in ["loja-01/a", "loja-02/a", "loja-02/b"] {
        let dir = pasta.path().join(p);
        std::fs::create_dir_all(&dir).unwrap();
        caminhos.push(dir.join("servidor.log"));
        std::fs::write(caminhos.last().unwrap(), p).unwrap();
    }
    caminhos.push(pasta.path().join("outro.log"));
    std::fs::write(&caminhos[3], "outro").unwrap();
    let mut r = vazio();
    r.soltar_arquivos(&caminhos);
    r.ate_mostrar(r"loja-01\…\servidor.log");
    assert!(r.contem(r"loja-02\…\servidor.log"));
    assert!(r.contem(r"b\servidor.log"));
    assert!(r.onde("outro.log").is_some());
    // Sem repetição, volta o nome curto.
    r.trocar(Modifiers::NONE);
    r.tecla(Key::W, CTRL);
    r.tecla(Key::Num1, CTRL);
    r.tecla(Key::W, CTRL);
    r.quadro(vec![]);
    assert!(r.onde("servidor.log").is_some(), "{:?}", r.textos);
}

#[test]
fn sem_espaco_ha_uma_lista_e_a_roda_desloca() {
    let nomes: Vec<String> = (10..30).map(|i| format!("a{i}")).collect();
    let nomes: Vec<&str> = nomes.iter().map(String::as_str).collect();
    let (_pasta, _, mut r) = com_abas(&nomes);
    r.ate("mostrar a ativa", |r| {
        r.onde("a29.log").is_some_and(|o| o.right() < LARGURA)
    });
    assert!(r.onde("a10.log").is_none());
    r.quadro(vec![Event::PointerMoved(pos2(
        500.0,
        crate::ui::menu::ALTURA + 15.0,
    ))]);
    for _ in 0..40 {
        r.quadro(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, 3.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }]);
    }
    r.ate("rolar", |r| r.onde("a10.log").is_some());
    assert_eq!(r.janela.ativa, 19, "a roda não troca de aba");
    r.clicar("20 ▼");
    r.clicar_no("a12.log", 1);
    assert_eq!(r.janela.ativa, 2);
    r.ate_mostrar("a12 0");
    let (_pasta, _, r) = com_abas(&["um", "dois"]);
    assert!(!r.contem("▼") || !r.contem("2 ▼"), "cabem todas");
}
