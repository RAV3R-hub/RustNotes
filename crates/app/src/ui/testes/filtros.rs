//! Os filtros por período e por campos, na janela.

use super::*;

const UM_DIA: usize = 86_400;
/// Como no Windows: um campo de texto do `egui` olha `command`.
const CTRL: Modifiers = Modifiers {
    command: true,
    ..Modifiers::CTRL
};

/// Uma linha por segundo, a partir da meia-noite de 02/01/2026.
pub(super) fn linha(segundo: usize) -> String {
    let (h, m, s) = (segundo / 3600 % 24, segundo / 60 % 60, segundo % 60);
    let dia = 2 + segundo / UM_DIA;
    let (pid, thread) = (1000 + segundo % 2, 20 + segundo % 3);
    format!(
        "2026-01-{dia:02}T{h:02}:{m:02}:{s:02}.500-0300 {pid:06} {thread:07} 1 AS-{} 1 1 LOG n{segundo} {}\n",
        segundo % 4,
        "x".repeat(20)
    )
}

pub(super) fn um_dia() -> String {
    (0..UM_DIA).map(linha).collect()
}

pub(super) fn gravar(texto: &str) -> tempfile::NamedTempFile {
    let mut arquivo = tempfile::NamedTempFile::new().unwrap();
    arquivo.write_all(texto.as_bytes()).unwrap();
    arquivo
}

/// Já com a barra e a parte do período abertas.
pub(super) fn no_periodo(caminho: &Path) -> Robo {
    com_a_parte(caminho, "Período", "fim do log")
}

fn nos_campos(caminho: &Path) -> Robo {
    com_a_parte(caminho, "Campos do log", "qualquer uma")
}

fn com_a_parte(caminho: &Path, titulo: &str, dentro: &str) -> Robo {
    let mut r = Robo::novo(Some(caminho));
    r.tamanho.y = 1000.0;
    r.tecla(Key::F, Modifiers::CTRL);
    r.clicar(titulo);
    r.ate_mostrar(dentro);
    // A animação da parte que se abre.
    for _ in 0..30 {
        r.quadro(vec![]);
    }
    r
}

/// Dez registros de três linhas: o cabeçalho e duas de uma pilha.
fn com_pilhas() -> String {
    let pilha = |s: usize| linha(s) + &format!("  em a.p {s}\n  em b.p {s}\n");
    (0..10).map(pilha).collect()
}

impl Robo {
    pub(super) fn periodo(&mut self, de: &str, ate: &str) {
        self.preencher(&[("De", de), ("Até", ate)]);
    }

    /// Clica com o botão direito no texto que contém `parte`.
    fn menu_em(&mut self, parte: &str) {
        self.ate_mostrar(parte);
        let texto = self.textos.iter().find(|t| t.0.contains(parte)).unwrap();
        let pos = pos2(texto.1.left() + 60.0, texto.1.center().y);
        self.quadro(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.quadro(vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.quadro(vec![]);
    }

    /// Troca os textos dos campos com estes rótulos e tecla Enter.
    fn preencher(&mut self, campos: &[(&str, &str)]) {
        for &(rotulo, texto) in campos {
            let rotulo = self.onde(rotulo).unwrap();
            self.clicar_em(pos2(rotulo.left() + 100.0, rotulo.center().y));
            self.tecla(Key::A, CTRL);
            if texto.is_empty() {
                self.tecla(Key::Delete, Modifiers::NONE);
            } else {
                self.digitar(texto);
            }
        }
        self.tecla(Key::Enter, Modifiers::NONE);
    }

    pub(super) fn primeira(&self) -> String {
        let v = self.vista();
        v.linhas
            .first()
            .map_or_else(String::new, |l| l.text.clone())
    }
}

#[test]
fn periodo_mostra_so_as_linhas_dele_e_le_so_o_trecho() {
    let arquivo = gravar(&um_dia());
    let mut r = no_periodo(arquivo.path());
    r.periodo("10:14", "10:15");
    r.ate_mostrar("120 de ");
    r.ate_mostrar("Só o trecho do período foi lido.");
    assert!(r.primeira().contains(" n36840 "), "{}", r.primeira());
    // O selo, o título e os campos dizem o que vale.
    assert!(r.contem("Filtro: 10:14 → 10:15"));
    assert!(r.contem("Período: 10:14 → 10:15"));
    assert!(r.contem("02/01/2026 10:14") && r.contem("02/01/2026 10:15"));

    r.clicar("Examinar tudo");
    r.ate_mostrar("120 linhas filtradas");
    r.ate("aviso some", |r| !r.contem("Só o trecho"));
    r.ate("mesmo lugar", |r| r.primeira().contains(" n36840 "));

    r.clicar_no("×", 1);
    r.ate("sem filtro", |r| r.vista().filtro.is_none());
    r.ate("campos vazios", |r| r.contem("fim do log"));
    r.ate("mesmo lugar", |r| r.primeira().contains(" n36840 "));
}

#[test]
fn periodo_sem_linhas_diz_de_quando_a_quando_o_log_vai() {
    let arquivo = gravar(&um_dia());
    let mut r = no_periodo(arquivo.path());
    r.periodo("05/01/2026", "");
    r.ate_mostrar("Nenhuma linha neste período.");
    assert!(r.contem("O log vai de 02/01/2026 00:00 a 02/01/2026 23:59."));
}

#[test]
fn erros_de_digitacao_mantem_o_filtro_anterior() {
    let arquivo = gravar(&um_dia());
    let mut r = no_periodo(arquivo.path());
    r.periodo("10:14", "10:14");
    r.ate_mostrar("60 de ");
    r.periodo("banana", "10:14");
    r.ate_mostrar("Não entendi a data.");
    assert!(r.contem("banana") && r.contem("Filtro: 10:14 → 10:14"));
    r.periodo("03/01/2026 10:00", "02/01/2026 10:00");
    r.ate_mostrar("O início vem depois do fim.");
    assert!(r.contem("60 de ") && r.contem("Filtro: 10:14 → 10:14"));
}

#[test]
fn sair_do_campo_aplica_e_a_meia_noite_pode_ser_atravessada() {
    let texto: String = (UM_DIA - 7200..UM_DIA + 7200).map(linha).collect();
    let arquivo = gravar(&texto);
    let mut r = no_periodo(arquivo.path());
    r.periodo("23:59", "00:00");
    r.ate_mostrar("120 linhas filtradas");
    assert!(r.contem("03/01/2026 00:00"));
    // Sem Enter: basta clicar fora.
    let ate = r.onde("Até").unwrap();
    r.clicar_em(pos2(ate.left() + 100.0, ate.center().y));
    r.tecla(Key::A, CTRL);
    r.digitar("03/01/2026 00:01");
    r.quadro(vec![]);
    assert!(r.contem("120 linhas filtradas"));
    r.tecla(Key::Tab, Modifiers::NONE);
    r.ate_mostrar("180 linhas filtradas");
}

#[test]
fn atalhos_partem_do_fim_do_log() {
    let arquivo = gravar(&um_dia());
    let mut r = no_periodo(arquivo.path());
    r.clicar("Atalhos ▼");
    r.clicar("Últimos 15 minutos do log");
    r.ate_mostrar("901 de ");
    assert!(r.contem("Filtro: 23:44:59 → fim"));
    r.clicar("Atalhos ▼");
    r.clicar("Limpar período");
    r.ate("sem filtro", |r| r.vista().filtro.is_none());
}

#[test]
fn fora_de_ordem_avisa_e_mostra_tudo() {
    // Uma hora repetida no meio, como em um relógio que voltou.
    let texto: String = (0..40_000).chain(36_000..UM_DIA).map(linha).collect();
    let arquivo = gravar(&texto);
    let mut r = no_periodo(arquivo.path());
    r.periodo("10:14", "10:15");
    r.ate_mostrar("240 linhas filtradas");
    r.ate_mostrar("As datas deste log não estão em ordem.");
    assert!(!r.contem("Examinar tudo"));
}

#[test]
fn sem_datas_a_parte_do_periodo_explica() {
    let mut r = curta();
    r.tecla(Key::F, Modifiers::CTRL);
    r.clicar("Período");
    r.ate_mostrar("Não reconheci data e hora neste arquivo.");
}

#[test]
fn periodo_com_texto_busca_e_copia() {
    let arquivo = gravar(&um_dia());
    let mut r = no_periodo(arquivo.path());
    r.periodo("10:14", "10:15");
    r.ate_mostrar("120 de ");
    r.filtrar(" AS-3 ");
    r.ate_mostrar("30 de ");
    assert!(r.contem("2 filtros:  AS-3  · 10:14 → 10:15"));
    r.buscar("n36879");
    r.ate("busca", |r| {
        r.linha_atual().is_some_and(|l| l.contains(" n36879 "))
    });
    r.tecla(Key::Escape, Modifiers::NONE);
    r.tecla(Key::A, CTRL);
    r.quadro(vec![Event::Copy]);
    r.ate("copiar", |r| !r.copiados.is_empty());
    let esperado: String = (36_840..36_960).filter(|s| s % 4 == 3).map(linha).collect();
    let copiado = r.copiados[0].replace("\r\n", "\n");
    assert_eq!(copiado.trim_end(), esperado.trim_end());
}

#[test]
fn na_rede_o_periodo_espera_enter_e_le_pouco() {
    let arquivo = gravar(&um_dia());
    let caminho = format!("rede:{}", arquivo.path().display());
    let mut r = no_periodo(Path::new(&caminho));
    let de = r.onde("De").unwrap();
    r.clicar_em(pos2(de.left() + 100.0, de.center().y));
    r.digitar("10:14");
    r.ate_mostrar("Tecle Enter para filtrar.");
    r.tecla(Key::Tab, Modifiers::NONE);
    r.quadro(vec![]);
    assert!(r.vista().filtro.is_none(), "pela rede, espera Enter");
    r.periodo("10:14", "10:14");
    r.ate_mostrar("60 linhas filtradas");
    r.ate_mostrar("Só o trecho do período foi lido.");
    assert!(!r.contem("podem demorar"));
}

#[test]
fn ao_vivo_as_linhas_depois_do_fim_nao_aparecem() {
    let texto: String = (0..100).map(linha).collect();
    let mut arquivo = gravar(&texto);
    let mut r = no_periodo(arquivo.path());
    r.periodo("00:01", "00:02");
    r.ate_mostrar("40 de 100 linhas");
    r.clicar("○ Ao vivo");
    let novas: String = (100..240).map(linha).collect();
    arquivo.write_all(novas.as_bytes()).unwrap();
    r.ate_mostrar("120 de 240 linhas");
    r.ate_mostrar("O período termina antes do fim do log.");
    r.ate("fim do período na tela", |r| {
        let v = r.vista();
        v.linhas.last().is_some_and(|l| l.text.contains(" n179 "))
    });
}

#[test]
fn ir_a_outro_programa_no_meio_da_data_nao_a_aplica() {
    let arquivo = gravar(&um_dia());
    let mut r = no_periodo(arquivo.path());
    let de = r.onde("De").unwrap();
    r.clicar_em(pos2(de.left() + 100.0, de.center().y));
    r.digitar("10:1");
    let mut fora = r.entrada(vec![Event::WindowFocused(false)]);
    fora.focused = false;
    r.rodar(fora);
    r.quadro(vec![]);
    std::thread::sleep(ESPERA_DO_FILTRO);
    r.quadro(vec![]);
    assert!(r.vista().filtro.is_none() && r.contem("10:1"));
    r.digitar("4");
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("Filtro: 10:14 → fim");
}

#[test]
fn campos_comparam_o_valor_inteiro_e_trazem_a_pilha() {
    let arquivo = gravar(&com_pilhas());
    let mut r = nos_campos(arquivo.path());
    r.preencher(&[("Thread", "21")]);
    r.ate_mostrar("9 de 30 linhas");
    assert!(r.contem("Filtro: Thread 21") && r.contem("Campos do log: Thread 21"));
    let textos: Vec<String> = r.vista().linhas.iter().map(|l| l.text.clone()).collect();
    assert!(textos[0].contains(" n1 ") && textos[1] == "  em a.p 1");
    r.preencher(&[("Sessão", "as-0, AS-3")]);
    r.ate_mostrar("6 de 30 linhas");
    assert!(r.contem("2 filtros: Thread 21 · Sessão as-0, AS-3"));
    r.preencher(&[("PID", "1x")]);
    r.ate_mostrar("PID: use só números");
    assert!(r.contem("6 de 30 linhas"), "o anterior continua valendo");
    r.preencher(&[("PID", "")]);
    r.preencher(&[("Thread", "2")]);
    r.ate_mostrar("Nenhuma linha corresponde ao filtro.");
    r.clicar("Limpar filtros");
    r.ate("sem filtro", |r| r.vista().filtro.is_none());
    r.ate("campos vazios", |r| r.contem("qualquer uma"));
}

#[test]
fn botao_direito_filtra_pelo_cabecalho_da_pilha() {
    let arquivo = gravar(&com_pilhas());
    let mut r = Robo::novo(Some(arquivo.path()));
    r.menu_em("em b.p 4");
    r.clicar("Filtrar por esta thread (0000021)");
    r.ate_mostrar("9 de 30 linhas");
    assert!(!r.contem("Filtrar por"), "o menu fechou");
    assert!(r.contem("em b.p 4"), "a linha clicada continua na tela");
    r.menu_em("em a.p 7");
    r.clicar("Filtrar por esta sessão (AS-3)");
    r.ate_mostrar("3 de 30 linhas");
    r.menu_em("em a.p 7");
    r.clicar("Filtrar por este PID (001001)");
    r.ate_mostrar("3 filtros");
}

#[test]
fn botao_direito_marca_o_periodo() {
    let arquivo = gravar(&com_pilhas());
    let mut r = Robo::novo(Some(arquivo.path()));
    r.menu_em("em b.p 7");
    r.clicar("Período: terminar nesta linha");
    r.ate_mostrar("24 de 30 linhas");
    r.menu_em(" n2 ");
    r.clicar("Período: começar nesta linha");
    r.ate_mostrar("18 de 30 linhas");
    assert!(r.contem("Filtro: 00:00:02 → 00:00:07"));
    r.menu_em(" n5 ");
    r.clicar("Período: terminar nesta linha");
    r.ate_mostrar("12 de 30 linhas");
}

#[test]
fn botao_direito_copia_a_linha_ou_a_selecao() {
    let arquivo = gravar(&com_pilhas());
    let mut r = Robo::novo(Some(arquivo.path()));
    r.menu_em("em b.p 4");
    r.clicar("Copiar linha");
    r.ate("copiar", |r| !r.copiados.is_empty());
    assert_eq!(r.copiados[0].trim_end(), "  em b.p 4");
    r.copiados.clear();
    r.tecla(Key::A, Modifiers::CTRL);
    r.menu_em("em b.p 4");
    r.clicar("Copiar");
    r.ate("copiar tudo", |r| !r.copiados.is_empty());
    assert_eq!(r.copiados[0].lines().count(), 30);
}

#[test]
fn sem_as_colunas_a_parte_dos_campos_explica() {
    let arquivo = gravar(&"2026-01-02 03:04:05 INFO oi\n".repeat(20));
    let mut r = Robo::novo(Some(arquivo.path()));
    r.tecla(Key::F, Modifiers::CTRL);
    r.clicar("Campos do log");
    r.ate_mostrar("Este log não tem as colunas do agente PASOE.");
    r.menu_em("INFO oi");
    r.ate_mostrar("Período: começar nesta linha");
    assert!(!r.contem("Filtrar por"));

    let mut r = curta();
    r.menu_em("linha 7");
    r.ate_mostrar("Esta linha não tem data nem campos.");
}

#[test]
fn campos_com_busca_selecao_e_numeros() {
    let arquivo = gravar(&com_pilhas());
    let mut r = nos_campos(arquivo.path());
    r.preencher(&[("Sessão", "AS-1")]);
    // Os registros 1, 5 e 9, com as pilhas deles.
    r.ate_mostrar("9 de 30 linhas");
    for n in ["4", "6", "16", "28", "30"] {
        assert!(r.onde(n).is_some(), "número {n}");
    }
    // A busca só acha o que o filtro mostra.
    r.buscar("em b.p");
    r.ate_mostrar("3 linhas encontradas");
    r.ate("primeira", |r| {
        r.linha_atual().as_deref() == Some("  em b.p 1")
    });
    r.tecla(Key::Escape, Modifiers::NONE);
    r.tecla(Key::A, Modifiers::CTRL);
    r.quadro(vec![Event::Copy]);
    r.ate("copiar", |r| !r.copiados.is_empty());
    let registro = |s: usize| linha(s) + &format!("  em a.p {s}\n  em b.p {s}\n");
    let esperado: String = [1, 5, 9].into_iter().map(registro).collect();
    assert_eq!(r.copiados[0].replace("\r\n", "\n"), esperado);
}

#[test]
fn campos_ao_vivo_e_em_outra_aba() {
    let mut arquivo = gravar(&com_pilhas());
    let mut r = nos_campos(arquivo.path());
    r.preencher(&[("Sessão", "AS-1")]);
    r.ate_mostrar("9 de 30 linhas");
    r.clicar("○ Ao vivo");
    // A pilha chega depois do cabeçalho dela.
    arquivo.write_all(linha(13).as_bytes()).unwrap();
    r.ate_mostrar("10 de 31 linhas");
    arquivo.write_all("  em c.p 13\n".as_bytes()).unwrap();
    r.ate_mostrar("11 de 32 linhas");
    r.ate_mostrar("em c.p 13");
    let outro = gravar("outro arquivo\n");
    r.soltar_arquivos(&[outro.path().into()]);
    r.ate_mostrar("outro arquivo");
    assert!(!r.contem("AS-1"), "cada aba tem os seus filtros");
}
