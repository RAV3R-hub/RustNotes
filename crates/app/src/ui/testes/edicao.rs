//! Editar e salvar pela janela, com o teclado, o mouse e os menus.

use std::sync::Mutex;

use egui::ViewportCommand;

use super::*;
use crate::ui::extrair::Sugestao;

const NADA: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::CTRL;

struct Caso {
    pasta: tempfile::TempDir,
    r: Robo,
}

impl Caso {
    /// Só leitura.
    fn aberto(texto: &str) -> Self {
        let pasta = tempfile::tempdir().unwrap();
        let caminho = pasta.path().join("a.log");
        std::fs::write(&caminho, texto).unwrap();
        let leitura = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
        let mut r = Robo::com_leitura(leitura, None);
        r.soltar_arquivos(&[caminho]);
        r.ate("abrir", |r| {
            let v = r.aba().leitura.tela().vista;
            v.is_some_and(|v| v.total.1)
        });
        r.quadro(vec![]);
        Self { pasta, r }
    }

    fn novo(texto: &str) -> Self {
        let mut c = Self::aberto(texto);
        c.r.tecla(Key::E, CTRL);
        c.r.ate("editar", |r| r.aba().escreve_agora());
        c.r.quadro(vec![]);
        c
    }

    fn no_disco(&self, nome: &str) -> String {
        std::fs::read_to_string(self.pasta.path().join(nome)).unwrap()
    }

    fn textos(&self) -> Vec<String> {
        let v = self.r.vista();
        v.linhas.iter().map(|l| l.text.clone()).collect()
    }

    fn ate_ficar(&mut self, linhas: &[&str]) {
        let certo: Vec<String> = linhas.iter().map(|l| (*l).into()).collect();
        self.r.ate(&format!("{linhas:?}"), |r| {
            let v = r.vista();
            let textos: Vec<_> = v.linhas.iter().map(|l| l.text.clone()).collect();
            textos == certo
        });
        self.r.quadro(vec![]);
    }

    fn salvar_como(&mut self, nome: &str) -> Arc<Mutex<Vec<(String, bool)>>> {
        let destino = self.pasta.path().join(nome);
        let vistas = Arc::new(Mutex::new(Vec::new()));
        let v = vistas.clone();
        self.r.janela.sistema.salvar = Arc::new(move |s: &Sugestao| {
            v.lock().unwrap().push((s.nome.clone(), s.salvar_como));
            Some(destino.clone())
        });
        vistas
    }
}

#[test]
fn abre_so_para_leitura_e_explica_como_editar() {
    let mut c = Caso::aberto("um\ndois\n");
    c.r.digitar("x");
    c.r.tecla(Key::Backspace, NADA);
    c.r.ate_mostrar("aberto só para leitura");
    assert_eq!(c.textos(), ["um", "dois"]);
    assert!(!c.r.aba().modificado());
    c.r.clicar("Permitir edição");
    c.r.ate("editar", |r| r.aba().escreve_agora());
    c.r.quadro(vec![]);
    assert!(!c.r.contem("só para leitura"));
    c.r.digitar("x");
    c.ate_ficar(&["xum", "dois", ""]);
}

#[test]
fn pacote_nunca_e_editado() {
    let pasta = tempfile::tempdir().unwrap();
    let caminho = pasta.path().join("a.log.gz");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(b"um\n").unwrap();
    std::fs::write(&caminho, gz.finish().unwrap()).unwrap();
    let mut r = Robo::no_pacote(&caminho);
    r.ate_mostrar("um");
    r.tecla(Key::E, CTRL);
    r.digitar("x");
    r.ate_mostrar("não pode ser editado");
    assert!(r.aba().edicao().is_none());
}

#[test]
fn digita_com_o_teclado_inteiro() {
    let mut c = Caso::novo("um\ndois\ntres\n");
    c.r.digitar("a");
    c.r.tecla(Key::Tab, NADA);
    c.r.digitar("ç");
    c.ate_ficar(&["a\tçum", "dois", "tres", ""]);
    // Tab e as setas não levaram o teclado para um botão.
    assert_eq!(c.r.ctx.memory(|m| m.focused()), None);
    c.r.tecla(Key::Backspace, NADA);
    c.r.tecla(Key::Backspace, NADA);
    c.r.tecla(Key::End, NADA);
    c.r.tecla(Key::Enter, NADA);
    c.r.tecla(Key::ArrowDown, NADA);
    c.r.tecla(Key::Delete, NADA);
    c.ate_ficar(&["aum", "", "ois", "tres", ""]);
    c.r.tecla(Key::End, CTRL);
    c.r.tecla(Key::ArrowUp, Modifiers::SHIFT);
    c.r.quadro(vec![Event::Paste("fim".into())]);
    c.ate_ficar(&["aum", "", "ois", "fim"]);
    for _ in 0..12 {
        c.r.tecla(Key::Z, CTRL);
    }
    c.ate_ficar(&["um", "dois", "tres", ""]);
    // O texto fica certo antes de a leitura responder aos últimos Ctrl+Z, que não fazem nada.
    c.r.ate("sem alterações", |r| !r.aba().modificado());
    for _ in 0..12 {
        c.r.tecla(Key::Y, CTRL);
    }
    c.ate_ficar(&["aum", "", "ois", "fim"]);
    c.r.tecla(Key::Z, CTRL | Modifiers::SHIFT);
    c.r.tecla(Key::A, CTRL);
    c.r.tecla(Key::Delete, NADA);
    c.ate_ficar(&[""]);
}

#[test]
fn clicar_poe_o_cursor_e_arrastar_seleciona() {
    let mut c = Caso::novo("abcdef\nghijkl\n");
    let pos = c.r.entre("ghijkl", 2);
    c.r.apertar(pos, NADA);
    c.r.digitar("X");
    c.ate_ficar(&["abcdef", "ghXijkl", ""]);
    let (de, para) = (c.r.entre("abcdef", 4), c.r.entre("ghXijkl", 3));
    c.r.quadros += 60;
    c.r.arrastar(de, para);
    c.r.digitar("-");
    c.ate_ficar(&["abcd-ijkl", ""]);
    // Com Shift, o clique estende a seleção.
    let pos = c.r.entre("abcd-ijkl", 1);
    c.r.apertar(pos, NADA);
    let pos = c.r.entre("abcd-ijkl", 4);
    c.r.apertar(pos, Modifiers::SHIFT);
    c.r.tecla(Key::Backspace, NADA);
    c.ate_ficar(&["a-ijkl", ""]);
    // Esc desfaz a seleção, e não o texto.
    c.r.tecla(Key::A, CTRL);
    c.r.ate("selecionar", |r| r.aba().ha_selecao());
    c.r.tecla(Key::Escape, NADA);
    c.r.ate("largar a seleção", |r| !r.aba().ha_selecao());
    c.r.digitar("!");
    c.ate_ficar(&["a-ijkl", "!"]);
}

#[test]
fn a_margem_arrastada_para_cima_pega_linhas_inteiras() {
    let mut c = Caso::novo("um\ndois\ntres\nquatro\n");
    let na_margem = |r: &Robo, t: &str| pos2(20.0, r.entre(t, 0).y);
    let (de, para) = (na_margem(&c.r, "tres"), na_margem(&c.r, "dois"));
    c.r.arrastar(de, para);
    c.r.tecla(Key::Delete, NADA);
    c.ate_ficar(&["um", "quatro", ""]);
}

#[test]
fn recortar_copiar_e_colar_pelo_menu() {
    let mut c = Caso::novo("um\ndois\n");
    c.r.tecla(Key::ArrowDown, Modifiers::SHIFT);
    c.r.ate("selecionar", |r| r.aba().ha_selecao());
    c.r.no_menu("Editar", "Copiar");
    c.r.ate("copiar", |r| !r.copiados.is_empty());
    assert_eq!(c.r.copiados.pop().unwrap(), "um\n");
    c.r.no_menu("Editar", "Recortar");
    c.ate_ficar(&["dois", ""]);
    assert_eq!(c.r.copiados.pop().unwrap(), "um\n");
    c.r.no_menu("Editar", "Colar");
    assert!(c.r.mandou(&ViewportCommand::RequestPaste));
    c.r.quadro(vec![Event::Paste("um\r\n".into())]);
    c.ate_ficar(&["um", "dois", ""]);
    c.r.no_menu("Editar", "Desfazer");
    c.ate_ficar(&["dois", ""]);
    c.r.no_menu("Editar", "Refazer");
    c.ate_ficar(&["um", "dois", ""]);
}

#[test]
fn salvar_marca_e_desmarca_a_aba() {
    let mut c = Caso::novo("um\n");
    assert!(c.r.contem("Editando"));
    c.r.digitar("zero ");
    c.r.ate_mostrar("Alterações não salvas");
    // A aba e o título são lidos em momentos diferentes do quadro.
    c.r.ate("marca na aba", |r| r.onde("● a.log").is_some());
    c.r.ate("título", |r| r.janela.titulo == "● RustNotes - a.log");
    c.r.tecla(Key::S, CTRL);
    c.r.ate_mostrar("a.log foi salvo.");
    assert_eq!(c.no_disco("a.log"), "zero um\n");
    c.r.ate("título", |r| r.janela.titulo == "RustNotes - a.log");
    c.r.ate("aba sem marca", |r| r.onde("● a.log").is_none());
    c.r.digitar("e meio ");
    c.ate_ficar(&["zero e meio um", ""]);
    c.r.no_menu("Arquivo", "Salvar");
    c.r.ate("salvar", |r| !r.aba().modificado());
    assert_eq!(c.no_disco("a.log"), "zero e meio um\n");
}

#[test]
fn salvar_como_troca_o_arquivo_da_aba() {
    let mut c = Caso::novo("um\n");
    let vistas = c.salvar_como("b.out");
    c.r.digitar("zero ");
    c.r.no_menu("Arquivo", "Salvar como…");
    c.r.ate_mostrar("b.out foi salvo.");
    assert_eq!(*vistas.lock().unwrap(), [("a.log".into(), true)]);
    assert_eq!(c.no_disco("a.log"), "um\n");
    assert_eq!(c.no_disco("b.out"), "zero um\n");
    c.r.ate("título", |r| r.janela.titulo == "RustNotes - b.out");
    let caminho = c.r.aba().caminho.clone();
    assert_eq!(caminho, Some(c.pasta.path().join("b.out")));
}

/// Digitar e fechar no mesmo quadro: o texto ainda nem chegou à leitura.
#[test]
fn fechar_a_aba_pergunta_antes() {
    let mut c = Caso::novo("um\n");
    let ctrl_w = |pressed| Event::Key {
        key: Key::W,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: CTRL,
    };
    c.r.quadro(vec![Event::Text("x".into()), ctrl_w(true), ctrl_w(false)]);
    c.r.ate_mostrar("a.log tem alterações");
    // Com a pergunta na tela, nada é digitado no texto.
    c.r.digitar("perdido");
    c.r.tecla(Key::Escape, NADA);
    c.r.ate("desistir", |r| !r.contem("tem alterações"));
    c.ate_ficar(&["xum", ""]);
    c.r.tecla(Key::W, CTRL);
    c.r.clicar("Salvar");
    c.r.ate("fechar", |r| r.aba().livre());
    assert_eq!(c.no_disco("a.log"), "xum\n");
}

#[test]
fn nao_salvar_fecha_sem_mudar_o_arquivo() {
    let mut c = Caso::novo("um\n");
    c.r.digitar("x");
    c.r.tecla(Key::W, CTRL);
    c.r.clicar("Não salvar");
    c.r.ate("fechar", |r| r.aba().livre());
    assert_eq!(c.no_disco("a.log"), "um\n");
}

#[test]
fn se_nao_deu_para_salvar_a_aba_continua_aberta() {
    let mut c = Caso::novo("um\n");
    c.r.digitar("x");
    c.ate_ficar(&["xum", ""]);
    let caminho = c.pasta.path().join("a.log");
    std::fs::rename(&caminho, c.pasta.path().join("a.1")).unwrap();
    std::fs::write(&caminho, "outro log\n").unwrap();
    c.r.tecla(Key::W, CTRL);
    c.r.clicar("Salvar");
    c.r.ate_mostrar("O arquivo não foi salvo.");
    c.r.quadro(vec![]);
    assert!(!c.r.contem("tem alterações"));
    assert_eq!(c.textos(), ["xum", ""]);
    assert_eq!(c.no_disco("a.log"), "outro log\n");
    c.salvar_como("b.log");
    c.r.clicar("Salvar como…");
    c.r.ate_mostrar("b.log foi salvo.");
    assert_eq!(c.no_disco("b.log"), "xum\n");
}

#[test]
fn sair_pergunta_por_uma_aba_de_cada_vez() {
    let mut c = Caso::novo("um\n");
    c.r.digitar("x");
    let outro = c.pasta.path().join("b.log");
    std::fs::write(&outro, "dois\n").unwrap();
    c.r.soltar_arquivos(&[outro]);
    c.r.ate("abrir", |r| {
        let v = r.aba().leitura.tela().vista;
        r.janela.ativa == 1 && v.is_some_and(|v| v.total.1)
    });
    c.r.tecla(Key::E, CTRL);
    c.r.ate("editar", |r| r.aba().escreve_agora());
    c.r.quadro(vec![]);
    c.r.digitar("y");

    c.r.pedir_para_sair();
    assert!(c.r.mandou(&ViewportCommand::CancelClose));
    c.r.clicar("Não salvar");
    c.r.ate_mostrar("b.log tem alterações");
    c.r.clicar("Cancelar");
    c.r.quadro(vec![]);
    assert!(!c.r.mandou(&ViewportCommand::Close));
    assert!(c.r.janela.abas.iter().all(Aba::modificado));

    // Depois de desistir, pergunta de novo sobre as duas.
    c.r.pedir_para_sair();
    c.r.ate_mostrar("a.log tem alterações");
    c.r.clicar("Salvar");
    c.r.ate_mostrar("b.log tem alterações");
    c.r.clicar("Não salvar");
    c.r.ate("sair", |r| r.mandou(&ViewportCommand::Close));
    assert_eq!(c.no_disco("a.log"), "xum\n");
    assert_eq!(c.no_disco("b.log"), "dois\n");
}

#[test]
fn recarregar_e_encerrar_perguntam_antes() {
    let mut c = Caso::novo("um\n");
    c.r.digitar("x");
    c.r.tecla(Key::F5, NADA);
    c.r.ate_mostrar("a.log tem alterações");
    c.r.clicar("Cancelar");
    c.r.tecla(Key::E, CTRL);
    c.r.ate_mostrar("a.log tem alterações");
    c.r.clicar("Não salvar");
    c.r.ate("encerrar", |r| r.aba().edicao().is_none());
    c.ate_ficar(&["um"]);
    // De novo na edição, sem contar com o que ficou para trás.
    c.r.tecla(Key::E, CTRL);
    c.r.ate("editar", |r| r.aba().escreve_agora());
    c.r.quadro(vec![]);
    assert!(!c.r.aba().modificado());
    c.r.tecla(Key::ArrowDown, NADA);
    c.r.digitar("y");
    c.ate_ficar(&["um", "y"]);
}

#[test]
fn a_busca_nao_recebe_o_texto_nem_o_contrario() {
    let mut c = Caso::novo("um\ndois\n");
    c.r.buscar("dois");
    c.r.ate("achar", |r| r.linha_atual().is_some());
    assert_eq!(c.textos(), ["um", "dois", ""]);
    let pos = c.r.entre("um", 2);
    c.r.apertar(pos, NADA);
    c.r.digitar("a");
    c.ate_ficar(&["uma", "dois", ""]);
}

#[test]
fn com_filtro_explica_por_que_nao_edita() {
    let mut c = Caso::novo("um\ndois\n");
    c.r.filtrar("doi");
    c.r.ate("filtrar", |r| r.vista().linhas.len() == 1);
    c.r.quadro(vec![]);
    let pos = c.r.entre("dois", 1);
    c.r.apertar(pos, NADA);
    c.r.digitar("x");
    c.r.ate_mostrar("Limpe os filtros para editar.");
    assert!(!c.r.aba().modificado());
}

#[test]
fn o_cursor_no_fim_de_uma_linha_longa_aparece() {
    let mut c = Caso::novo(&format!("{}FIM\n", "x".repeat(1000)));
    assert!(!c.r.contem("FIM"));
    c.r.tecla(Key::End, NADA);
    c.r.ate_mostrar("FIM");
    c.r.tecla(Key::Home, NADA);
    c.r.ate("voltar", |r| r.aba().coluna == 0);
}

#[test]
fn o_log_que_cresce_pergunta_antes_de_salvar() {
    let mut c = Caso::novo("um\n");
    c.r.digitar("x");
    let mut f = std::fs::OpenOptions::new();
    let mut f = f.append(true).open(c.pasta.path().join("a.log")).unwrap();
    f.write_all(b"dois\n").unwrap();
    drop(f);
    c.r.ate_mostrar("+5 bytes no disco");
    c.r.tecla(Key::S, CTRL);
    c.r.ate_mostrar("Outro programa acrescentou 5 bytes");
    c.r.clicar("Salvar mesmo assim");
    c.r.ate("salvar", |r| !r.aba().modificado());
    assert_eq!(c.no_disco("a.log"), "xum\ndois\n");
}

/// Sem alterações, mas com uma cópia grande sendo gravada.
fn salvando_uma_copia() -> (Caso, String) {
    let texto = "linha inventada\n".repeat(4_000_000);
    let mut c = Caso::novo(&texto);
    c.salvar_como("b.out");
    c.r.no_menu("Arquivo", "Salvar como…");
    c.r.ate("começar a salvar", |r| {
        r.aba().edicao().is_some_and(|e| e.salvando)
    });
    assert!(!c.r.aba().modificado());
    (c, texto)
}

#[test]
fn fechar_a_aba_espera_a_copia_terminar() {
    let (mut c, texto) = salvando_uma_copia();
    c.r.tecla(Key::W, CTRL);
    c.r.ate("fechar", |r| r.aba().livre());
    assert!(c.no_disco("b.out") == texto, "a cópia não ficou inteira");
}

#[test]
fn sair_espera_a_copia_terminar() {
    let (mut c, texto) = salvando_uma_copia();
    c.r.pedir_para_sair();
    assert!(c.r.mandou(&ViewportCommand::CancelClose));
    c.r.ate("sair", |r| r.mandou(&ViewportCommand::Close));
    assert!(c.no_disco("b.out") == texto, "a cópia não ficou inteira");
}

#[test]
fn se_a_copia_falhar_ao_fechar_a_aba_mostra_por_que() {
    let (mut c, _) = salvando_uma_copia();
    std::fs::write(c.pasta.path().join("b.out"), "de outro programa").unwrap();
    c.r.tecla(Key::W, CTRL);
    c.r.ate_mostrar("O arquivo não foi salvo.");
    assert!(!c.r.aba().livre());
    assert_eq!(c.no_disco("b.out"), "de outro programa");
}
