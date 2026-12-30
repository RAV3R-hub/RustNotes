//! A barra de favoritos, com pastas de mentira e de verdade.

use std::collections::HashMap;
use std::sync::Mutex;

use rustnotes_core::favoritos::conferente::{Conferente, Falha};
use rustnotes_core::favoritos::explorador::Explorador;
use rustnotes_core::favoritos::guarda::Guarda;
use rustnotes_core::favoritos::lista::{Categoria, Favorito, Lista, Mudanca};
use rustnotes_core::favoritos::modelo::{Dia, Modelo};
use rustnotes_core::preferencias::Tema;

use super::*;

const CTRL: Modifiers = Modifiers::CTRL;
const HOJE: &str = "app.agent.2026-01-02.log";

type Pastas = Arc<Mutex<HashMap<PathBuf, Result<Vec<String>, Falha>>>>;

fn dia() -> Dia {
    Dia::novo(2026, 1, 2).unwrap()
}

pub(super) fn favorito(nome: &str, categoria: Option<&str>, pasta: &str, modelo: &str) -> Favorito {
    let m = Modelo::novo(modelo, None).unwrap();
    let mut f = Favorito::novo(nome, categoria.map(String::from), pasta.into(), &m);
    f.id = nome.into();
    f
}

pub(super) fn categoria(id: &str, dentro_de: Option<&str>) -> Mudanca {
    let mut c = Categoria::nova(id, dentro_de.map(String::from));
    c.id = id.into();
    Mudanca::Criar(c)
}

pub(super) struct Cena {
    pub(super) r: Robo,
    pastas: Pastas,
}

impl Cena {
    /// Já com a barra aberta. As pastas que não estão em `pastas` não respondem.
    pub(super) fn nova(mudancas: &[Mudanca], pastas: &[(&str, Result<&[&str], Falha>)]) -> Self {
        let usuario = Arc::new(tempfile::tempdir().unwrap());
        Guarda::nova(usuario.path().into()).mudar(mudancas).unwrap();
        let leitura = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
        let mut r = Robo::do_usuario(usuario, leitura, None);
        let nomes = |n: &[&str]| n.iter().map(|n| (*n).to_owned()).collect();
        let mapa = pastas.iter().map(|(p, r)| (PathBuf::from(p), r.map(nomes)));
        let pastas: Pastas = Arc::new(Mutex::new(mapa.collect()));
        let delas = pastas.clone();
        r.janela.painel.conferente = Conferente::com(
            move |pasta, cada| {
                let r = delas.lock().unwrap().get(pasta).cloned();
                r.unwrap_or(Err(Falha::SemResposta))?
                    .iter()
                    .for_each(|n| cada(n));
                Ok(())
            },
            || {},
        );
        r.janela.painel.hoje = Box::new(dia);
        r.janela.painel.onde_soltou = Box::new(|_| Some(pos2(100.0, 400.0)));
        r.tecla(Key::B, CTRL);
        r.ate_mostrar("Favoritos");
        Self { r, pastas }
    }

    fn guardada(&self) -> Lista {
        let g = Guarda::nova(self.r.pasta.path().into());
        g.ler().unwrap().lista
    }

    fn ate_guardar(&mut self, o_que: &str, cond: impl Fn(&Lista) -> bool) {
        let g = Guarda::nova(self.r.pasta.path().into());
        self.r.ate(o_que, |_| cond(&g.ler().unwrap().lista));
    }

    fn menu(&mut self, texto: &str) {
        self.r.ate_mostrar(texto);
        let pos = self.r.onde(texto).unwrap().center();
        self.r.quadro(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.r.quadro(vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.r.quadro(vec![]);
    }

    /// Com um clique duplo.
    fn abrir(&mut self, favorito: &str) {
        self.pausa();
        self.r.clicar(favorito);
        self.r.clicar(favorito);
    }

    /// Para o próximo clique não se juntar ao anterior.
    fn pausa(&mut self) {
        for _ in 0..90 {
            self.r.quadro(vec![]);
        }
    }

    /// O símbolo desenhado na mesma linha deste nome.
    fn simbolo(&self, nome: &str) -> String {
        let y = self.r.onde(nome).unwrap().center().y;
        let mesmos = self
            .r
            .textos
            .iter()
            .filter(|t| (t.1.center().y - y).abs() < 6.0 && t.1.right() < 300.0 && t.0 != nome);
        // O + de cada categoria não é um sinal.
        mesmos.map(|t| &*t.0).filter(|t| *t != "+").collect()
    }

    fn passar_o_mouse(&mut self, nome: &str) {
        let pos = self.r.onde(nome).unwrap().center();
        self.r.quadro(vec![Event::PointerMoved(pos)]);
        for _ in 0..90 {
            self.r.quadro(vec![]);
        }
    }
}

const P: &str = r"\\servidor-exemplo\logs";
const MODELO: &str = "app.agent.{data}.log";

fn um(pastas: &[(&str, Result<&[&str], Falha>)]) -> Cena {
    let f = favorito("Loja 01", None, P, MODELO);
    Cena::nova(&[Mudanca::Incluir(vec![f])], pastas)
}

#[test]
fn cada_situacao_tem_o_seu_sinal() {
    let f = |nome: &str, pasta: &str, modelo: &str| favorito(nome, None, pasta, modelo);
    let favoritos = vec![
        f("achado", P, MODELO),
        f("faltando", P, "app.{data}.log"),
        f("calado", r"\\desligado\logs", MODELO),
        f("proibido", r"\\proibido\logs", MODELO),
        f("sem pasta", r"\\servidor-exemplo\nada", MODELO),
    ];
    let mut c = Cena::nova(
        &[Mudanca::Incluir(favoritos)],
        &[
            (P, Ok(&[HOJE, "app.2026-01-01.log"])),
            (r"\\proibido\logs", Err(Falha::SemAcesso)),
            (r"\\servidor-exemplo\nada", Err(Falha::PastaNaoExiste)),
        ],
    );
    c.r.ate("todos", |r| !r.contem("…"));
    let sinais = ["achado", "faltando", "calado", "proibido", "sem pasta"].map(|n| c.simbolo(n));
    assert_eq!(sinais, ["", "⚠", "⊘", "⊘", "⚠"]);
    c.passar_o_mouse("faltando");
    assert!(c.r.contem("Log não encontrado"));
    assert!(c.r.contem("app.2026-01-02.log"));
    assert!(c.r.contem("O mais recente é o de 01/01/2026."));
    c.passar_o_mouse("calado");
    assert!(c.r.contem("O servidor não respondeu."));
    assert!(!c.r.contem("Log não encontrado"), "{:?}", c.r.textos);
}

#[test]
fn o_clique_duplo_abre_o_de_hoje_e_depois_volta_a_aba() {
    let pasta = tempfile::tempdir().unwrap();
    for (nome, texto) in [
        (HOJE, "de hoje\n"),
        ("app.agent.2026-01-01.log", "de ontem\n"),
    ] {
        std::fs::write(pasta.path().join(nome), texto).unwrap();
    }
    let p = pasta.path().to_str().unwrap();
    let mut c = Cena::nova(
        &[Mudanca::Incluir(vec![favorito("Loja 01", None, p, MODELO)])],
        &[(p, Ok(&[HOJE, "app.agent.2026-01-01.log"]))],
    );
    // Sem esperar a resposta: o clique fica valendo.
    c.abrir("Loja 01");
    c.r.ate_mostrar("de hoje");
    assert_eq!(c.simbolo("Loja 01"), "●");
    c.r.tecla(Key::T, Modifiers::NONE);
    let outro = pasta.path().join("app.agent.2026-01-01.log");
    c.r.janela.painel.onde_soltou = Box::new(|_| None);
    c.r.soltar_arquivos(&[outro]);
    c.r.ate_mostrar("de ontem");
    c.abrir("Loja 01");
    c.r.ate_mostrar("de hoje");
    assert_eq!(c.r.janela.abas.len(), 2);
}

#[test]
fn sem_o_log_de_hoje_o_de_ontem_so_abre_com_um_clique_que_diz_a_data() {
    let ontem = "app.agent.2026-01-01.log";
    let mut c = um(&[(P, Ok(&[ontem]))]);
    c.abrir("Loja 01");
    c.r.ate_mostrar("O log de hoje, 02/01/2026, ainda não existe:");
    assert!(c.r.janela.abas[0].livre(), "nada abriu");
    // O log nasce, e verificar de novo o abre.
    c.pastas
        .lock()
        .unwrap()
        .insert(P.into(), Ok(vec![ontem.into(), HOJE.into()]));
    c.r.clicar("Verificar de novo");
    c.r.ate("abrir o de hoje", |r| {
        r.aba().caminho.as_ref().is_some_and(|c| c.ends_with(HOJE))
    });
    assert!(!c.r.contem("ainda não existe"));

    let mut c = um(&[(P, Ok(&[ontem]))]);
    c.abrir("Loja 01");
    c.r.clicar("Abrir o de 01/01/2026");
    let caminho = c.r.aba().caminho.clone();
    assert!(caminho.unwrap().ends_with(ontem));
}

#[test]
fn servidor_calado_nao_oferece_outro_dia_nem_diz_que_falta() {
    let mut c = um(&[]);
    c.abrir("Loja 01");
    c.r.ate_mostrar("O servidor não respondeu.");
    assert!(!c.r.contem("ainda não existe"));
    assert!(!c.r.contem("Abrir o de"));
    c.r.tecla(Key::Escape, Modifiers::NONE);
    assert!(!c.r.contem("O log de hoje não abriu"));
}

#[test]
fn adiciona_pela_aba_e_lembra_na_proxima_vez() {
    let pasta = tempfile::tempdir().unwrap();
    let logs = pasta.path().join("loja07").join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join(HOJE), "texto\n").unwrap();
    let mut c = Cena::nova(&[], &[(logs.to_str().unwrap(), Ok(&[HOJE]))]);
    assert!(c.r.contem("Nenhum favorito ainda."));
    c.r.janela.painel.onde_soltou = Box::new(|_| Some(pos2(800.0, 400.0)));
    c.r.soltar_arquivos(&[logs.join(HOJE)]);
    c.r.ate_mostrar("texto");
    c.menu(HOJE);
    c.r.clicar("Adicionar aos favoritos…");
    c.r.ate_mostrar(&format!("✔ Hoje abriria: {HOJE}"));
    assert!(c.r.contem("app.agent.{data}.log"));
    c.r.clicar("Salvar");
    c.r.ate_mostrar("loja07 - app.agent");
    c.ate_guardar("gravar", |l| l.favoritos.len() == 1);
    let f = c.guardada().favoritos.remove(0);
    assert_eq!((f.pasta, &*f.modelo), (logs, MODELO));
    assert_eq!(f.data.as_deref(), Some("AAAA-MM-DD"));

    // A barra volta aberta, com a mesma lista.
    let usuario = c.r.pasta.clone();
    drop(c);
    let leitura = Leitura::iniciar_abrindo(abrir_pacote_teste, || {});
    let mut r = Robo::do_usuario(usuario, leitura, None);
    r.ate_mostrar("loja07 - app.agent");
}

#[test]
fn solto_na_barra_vira_favorito_e_fora_dela_abre() {
    let pasta = tempfile::tempdir().unwrap();
    let nomes = ["a.2026-01-02.log", "catalina.out"];
    let caminhos = nomes.map(|n| pasta.path().join(n));
    for c in &caminhos {
        std::fs::write(c, "x\n").unwrap();
    }
    let mut c = Cena::nova(&[], &[]);
    c.r.soltar_arquivos(&caminhos);
    c.r.ate_mostrar("a.{data}.log");
    assert!(c.r.janela.abas[0].livre());
    c.r.clicar("Salvar");
    // Um formulário por arquivo.
    c.r.ate_mostrar("Nome fixo.");
    c.r.clicar("Salvar");
    c.ate_guardar("os dois", |l| l.favoritos.len() == 2);
    assert_eq!(c.guardada().favoritos[1].modelo, "catalina.out");
    assert_eq!(c.guardada().favoritos[1].data, None);
}

#[test]
fn escrever_a_pasta_nao_consulta_o_servidor_a_cada_letra() {
    let mut c = Cena::nova(&[], &[]);
    let consultas = Arc::new(Mutex::new(Vec::new()));
    let feitas = consultas.clone();
    c.r.janela.painel.conferente = Conferente::com(
        move |p, _| {
            feitas.lock().unwrap().push(p.to_owned());
            Ok(())
        },
        || {},
    );
    c.r.clicar("+");
    c.r.clicar("Adicionar favorito…");
    c.r.digitar("Loja");
    for (rotulo, letras) in [("Pasta", P), ("Arquivo", "catalina.out")] {
        // O menu também tem um "Arquivo".
        let rotulo = c.r.textos.iter().rfind(|t| t.0 == rotulo).unwrap().1;
        c.r.clicar_em(pos2(rotulo.left() + 150.0, rotulo.center().y));
        for l in letras.chars() {
            c.r.digitar(&l.to_string());
        }
    }
    assert!(consultas.lock().unwrap().is_empty());
    c.r.clicar("Verificar se existe");
    c.r.ate_mostrar("(não encontrado)");
    assert_eq!(*consultas.lock().unwrap(), [PathBuf::from(P)]);
}

#[test]
fn categorias_e_subcategorias() {
    let mut c = um(&[(P, Ok(&[HOJE]))]);
    for (menu, item, nome) in [
        (None, "Nova categoria…", "Produção"),
        (Some("Produção"), "Nova subcategoria…", "Sul"),
    ] {
        match menu {
            Some(m) => c.menu(m),
            None => c.r.clicar("+"),
        }
        c.r.clicar(item);
        c.r.digitar(nome);
        c.r.tecla(Key::Enter, Modifiers::NONE);
        c.r.ate_mostrar(nome);
    }
    c.menu("Loja 01");
    c.r.clicar("Mover para");
    c.r.clicar("Produção › Sul");
    c.ate_guardar("mover", |l| {
        let f = &l.favoritos[0];
        let sul = l.categorias.iter().find(|c| c.nome == "Sul");
        sul.is_some_and(|s| f.categoria.as_ref() == Some(&s.id) && s.dentro_de.is_some())
    });
    assert!(!c.r.contem("Sem categoria"));
    // Excluir diz o que há dentro, e manter o conteúdo sobe um nível.
    c.menu("Sul");
    c.r.clicar("Excluir…");
    c.r.ate_mostrar("Dentro dela: 1 favorito.");
    c.r.clicar("Manter o conteúdo em “Produção”");
    c.ate_guardar("subir", |l| {
        l.categorias.len() == 1 && l.favoritos[0].categoria.as_ref() == Some(&l.categorias[0].id)
    });
    c.menu("Produção");
    c.r.clicar("Renomear…");
    c.r.tecla(Key::A, CTRL | Modifiers::COMMAND);
    c.r.digitar("Testes");
    c.r.clicar("Salvar");
    c.r.ate_mostrar("Testes");
    c.menu("Testes");
    c.r.clicar("Excluir…");
    c.r.clicar("Excluir tudo");
    c.ate_guardar("tudo", |l| *l == Lista::default());
}

#[test]
fn categoria_recolhida_avisa_o_que_ja_se_sabe_e_nao_consulta() {
    let dentro =
        |n: &str, cat, pasta| Mudanca::Incluir(vec![favorito(n, Some(cat), pasta, MODELO)]);
    let mut c = Cena::nova(
        &[
            categoria("Produção", None),
            categoria("Sul", Some("Produção")),
            dentro("Loja 01", "Sul", P),
            categoria("Outra", None),
            dentro("Loja 02", "Outra", r"\\desligado\logs"),
        ],
        &[(P, Ok(&[]))],
    );
    c.r.ate("verificar", |r| r.contem("Loja 01") && !r.contem("…"));
    c.r.clicar("Produção");
    c.r.clicar("Outra");
    c.r.ate("recolher", |r| !r.contem("Loja 0"));
    assert_eq!(c.simbolo("Produção"), "▸⚠");
    // O servidor não respondeu: não é o mesmo que faltar.
    assert_eq!(c.simbolo("Outra"), "▸");
    // Recolhida, ninguém pergunta por ela.
    let consultas = Arc::new(Mutex::new(0));
    let feitas = consultas.clone();
    c.r.janela.painel.conferente = Conferente::com(
        move |_, _| {
            *feitas.lock().unwrap() += 1;
            Ok(())
        },
        || {},
    );
    for _ in 0..20 {
        c.r.quadro(vec![]);
    }
    assert_eq!(*consultas.lock().unwrap(), 0);
    assert_eq!(c.simbolo("Produção"), "▸", "ainda não se sabe nada");
}

#[test]
fn em_uma_janela_estreita_so_uma_barra_aparece() {
    let arquivo = tempfile::tempdir().unwrap();
    let arquivo = arquivo.path().join("a.log");
    std::fs::write(&arquivo, "conteúdo\n").unwrap();
    let mut c = um(&[(P, Ok(&[HOJE]))]);
    c.r.janela.painel.onde_soltou = Box::new(|_| None);
    c.r.soltar_arquivos(&[arquivo]);
    c.r.ate_mostrar("conteúdo");
    c.r.tecla(Key::F, CTRL);
    c.r.quadro(vec![]);
    assert!(
        c.r.contem("Loja 01") && c.r.contem("Filtrar linhas"),
        "cabem as duas"
    );
    c.r.tamanho = vec2(480.0, 800.0);
    c.r.quadro(vec![]);
    assert!(!c.r.contem("Loja 01") && c.r.contem("Filtrar linhas"));
    c.r.tecla(Key::B, CTRL);
    c.r.quadro(vec![]);
    assert!(c.r.contem("Loja 01") && !c.r.contem("Filtrar linhas"));
    c.r.tecla(Key::F, CTRL);
    c.r.quadro(vec![]);
    assert!(!c.r.contem("Loja 01") && c.r.contem("Filtrar linhas"));
    c.r.tamanho = vec2(1200.0, 800.0);
    c.r.quadro(vec![]);
    assert!(c.r.contem("Loja 01") && c.r.contem("Filtrar linhas"));
}

#[test]
fn o_tema_escolhido_vale_na_proxima_vez() {
    let mut c = Cena::nova(&[], &[]);
    for (nome, escuro) in [("Escuro", true), ("Claro", false), ("Escuro", true)] {
        c.r.clicar("Exibir");
        c.r.quadro(vec![]);
        c.r.no_menu("Tema", nome);
        c.r.quadro(vec![]);
        assert_eq!(c.r.ctx.global_style().visuals.dark_mode, escuro);
    }
    let usuario = c.r.pasta.clone();
    drop(c);
    let r = Robo::do_usuario(
        usuario,
        Leitura::iniciar_abrindo(abrir_pacote_teste, || {}),
        None,
    );
    assert!(r.ctx.global_style().visuals.dark_mode);
    assert_eq!(tema::escolhido(&r.ctx), Tema::Escuro);
}

#[test]
fn a_resposta_da_pasta_nao_move_o_botao_salvar() {
    let mut c = Cena::nova(&[], &[(P, Ok(&[]))]);
    c.r.janela
        .painel
        .adicionar(&PathBuf::from(P).join(HOJE), None);
    c.r.ate_mostrar("Salvar");
    c.r.quadro(vec![]);
    let antes = c.r.onde("Salvar");
    c.r.ate_mostrar("(não encontrado)");
    c.r.quadro(vec![]);
    assert_eq!(c.r.onde("Salvar"), antes);
    // Nem uma falha, que ocupa mais uma linha.
    c.pastas
        .lock()
        .unwrap()
        .insert(P.into(), Err(Falha::SemResposta));
    c.r.janela.painel.conferente.ja(Path::new(P));
    c.r.ate_mostrar("O servidor não respondeu.");
    c.r.quadro(vec![]);
    assert_eq!(c.r.onde("Salvar"), antes);
}

/// `Produção` com `Sul` (Loja 01 e Loja 02) e Loja 03; `Outra` vazia; Solto fora de todas.
fn arvore(pastas: &[(&str, Result<&[&str], Falha>)]) -> Cena {
    let f = |n: &str, c, m: &str| favorito(n, c, P, m);
    Cena::nova(
        &[
            categoria("Produção", None),
            categoria("Sul", Some("Produção")),
            categoria("Outra", None),
            Mudanca::Incluir(vec![
                f("Loja 01", Some("Sul"), MODELO),
                f("Loja 02", Some("Sul"), "acesso.{data}.log"),
                f("Loja 03", Some("Produção"), "catalina.out"),
                f("Solto", None, "outro.out"),
            ]),
        ],
        pastas,
    )
}

/// Onde soltar em relação a uma linha: em cima, no meio ou embaixo dela.
#[derive(Clone, Copy)]
enum Parte {
    Cima,
    Meio,
    Baixo,
}

impl Cena {
    fn arrastar(&mut self, o_que: &str, ate: &str, parte: Parte) {
        let de = self.r.onde(o_que).unwrap().center();
        let para = self.r.onde(ate).unwrap().center();
        let dy = match parte {
            Parte::Cima => -10.0,
            Parte::Meio => 0.0,
            Parte::Baixo => 10.0,
        };
        let fim = pos2(para.x, para.y + dy);
        self.r.botao(de, true);
        for i in 1_u8..=8 {
            let onde = de + (fim - de) * (f32::from(i) / 8.0);
            self.r.quadro(vec![Event::PointerMoved(onde)]);
        }
        self.r.botao(fim, false);
        self.r.quadro(vec![]);
    }

    /// Os nomes da barra, de cima para baixo.
    fn ordem(&self) -> Vec<&str> {
        let nomes = [
            "Produção",
            "Sul",
            "Outra",
            "Loja 01",
            "Loja 02",
            "Loja 03",
            "Solto",
        ];
        let da_barra = self.r.textos.iter().filter(|t| nomes.contains(&&*t.0));
        let mut da_barra: Vec<_> = da_barra.map(|t| (t.1.center().y, &*t.0)).collect();
        da_barra.sort_by(|a, b| a.0.total_cmp(&b.0));
        da_barra.into_iter().map(|t| t.1).collect()
    }

    fn fora_de(&self, nome: &str) -> Option<String> {
        let l = &self.r.janela.painel.lista_atual();
        let f = l.favoritos.iter().find(|f| f.nome == nome);
        let f = f.map(|f| f.categoria.clone());
        f.unwrap_or_else(|| l.categoria(nome).unwrap().dentro_de.clone())
    }
}

#[test]
fn arrastar_favoritos() {
    let mut c = arvore(&[(P, Ok(&[]))]);
    let inicio = [
        "Produção",
        "Sul",
        "Loja 01",
        "Loja 02",
        "Loja 03",
        "Outra",
        "Solto",
    ];
    assert_eq!(c.ordem(), inicio);
    c.arrastar("Loja 02", "Loja 01", Parte::Cima);
    assert_eq!(c.ordem()[2..4], ["Loja 02", "Loja 01"]);
    c.arrastar("Loja 02", "Loja 01", Parte::Baixo);
    assert_eq!(c.ordem(), inicio);
    // Para outra categoria, e para fora de todas.
    c.arrastar("Loja 01", "Outra", Parte::Meio);
    assert_eq!(c.fora_de("Loja 01").as_deref(), Some("Outra"));
    c.arrastar("Loja 01", "Solto", Parte::Baixo);
    assert_eq!(c.fora_de("Loja 01"), None);
    assert_eq!(c.ordem().last(), Some(&"Loja 01"));
    // Soltar fora da barra não muda nada, nem Esc no meio do caminho.
    let antes = c.r.janela.painel.lista_atual().clone();
    let de = c.r.onde("Loja 03").unwrap().center();
    c.r.botao(de, true);
    c.r.quadro(vec![Event::PointerMoved(pos2(700.0, 400.0))]);
    c.r.botao(pos2(700.0, 400.0), false);
    let outra = c.r.onde("Outra").unwrap().center();
    c.r.botao(de, true);
    c.r.quadro(vec![Event::PointerMoved(outra)]);
    c.r.tecla(Key::Escape, Modifiers::NONE);
    c.r.botao(outra, false);
    assert_eq!(*c.r.janela.painel.lista_atual(), antes);
    // E nada disso abriu um log.
    assert!(c.r.janela.abas[0].livre() && !c.r.contem("não abriu"));
    c.ate_guardar("a ordem", |l| *l == antes);
}

#[test]
fn arrastar_categorias_leva_o_que_esta_dentro() {
    let mut c = arvore(&[(P, Ok(&[]))]);
    c.arrastar("Outra", "Produção", Parte::Cima);
    assert_eq!(c.ordem()[..2], ["Outra", "Produção"]);
    // Dentro de outra, e de volta para fora.
    c.arrastar("Outra", "Produção", Parte::Meio);
    assert_eq!(c.fora_de("Outra").as_deref(), Some("Produção"));
    c.arrastar("Outra", "Produção", Parte::Cima);
    assert_eq!(c.fora_de("Outra"), None);
    c.arrastar("Sul", "Outra", Parte::Meio);
    assert_eq!(c.fora_de("Sul").as_deref(), Some("Outra"));
    // Nenhuma cabe dentro dela mesma.
    let antes = c.r.janela.painel.lista_atual().clone();
    c.arrastar("Outra", "Sul", Parte::Meio);
    assert_eq!(*c.r.janela.painel.lista_atual(), antes);
    // Uma que tem subcategorias entra em outra.
    c.arrastar("Outra", "Produção", Parte::Meio);
    assert_eq!(c.fora_de("Outra").as_deref(), Some("Produção"));
    assert_eq!(
        c.fora_de("Sul").as_deref(),
        Some("Outra"),
        "o que está dentro vai junto"
    );
}

#[test]
fn abre_todos_os_de_uma_categoria_e_diz_os_que_faltaram() {
    let pasta = tempfile::tempdir().unwrap();
    let nomes = [HOJE, "catalina.out"];
    for n in nomes {
        std::fs::write(pasta.path().join(n), "x\n").unwrap();
    }
    let p = pasta.path().to_str().unwrap();
    let f = |n: &str, c, m: &str| favorito(n, Some(c), p, m);
    let mut c = Cena::nova(
        &[
            categoria("Produção", None),
            categoria("Sul", Some("Produção")),
            // Recolhida: ninguém tinha perguntado por ela ainda.
            Mudanca::Recolher("Produção".into(), true),
            Mudanca::Incluir(vec![
                f("Loja 01", "Sul", MODELO),
                f("Loja 02", "Sul", "acesso.{data}.log"),
                f("Loja 03", "Produção", "catalina.out"),
                favorito("Loja 04", Some("Sul"), r"\\desligado\x", MODELO),
            ]),
        ],
        &[(p, Ok(&nomes))],
    );
    c.menu("Produção");
    c.r.clicar("Abrir todos os de hoje");
    c.r.ate_mostrar("Alguns logs de hoje não abriram");
    assert!(c.r.contem("Não encontrado: acesso.2026-01-02.log"));
    assert!(c.r.contem("O servidor não respondeu."));
    let abertos = c.r.janela.abas.iter().filter_map(|a| a.caminho.clone());
    let abertos: Vec<_> = abertos.map(|c| c.file_name().unwrap().to_owned()).collect();
    assert_eq!(abertos, nomes);
    c.r.clicar("Fechar");
    assert!(!c.r.contem("não abriram"));
}

#[test]
fn cadastra_varios_logs_de_uma_pasta() {
    let mut c = Cena::nova(
        &[
            categoria("Produção", None),
            Mudanca::Incluir(vec![favorito("Já", None, P, "catalina.out")]),
        ],
        &[(P, Ok(&["catalina.out"]))],
    );
    c.r.janela.painel.explorador = Explorador::com(
        |_, cada| {
            for n in [
                HOJE,
                "app.agent.2026-01-01.log",
                "acesso.2026-01-01.log",
                "catalina.out",
            ] {
                cada(n);
            }
            Ok(())
        },
        || {},
    );
    c.menu("Produção");
    c.r.clicar("Adicionar vários de uma pasta…");
    c.r.digitar(P);
    c.r.clicar("Listar");
    c.r.ate_mostrar("2 arquivos, o último de 02/01/2026");
    assert!(c.r.contem("já está nos favoritos"));
    c.r.clicar("catalina.out"); // desligado
    c.r.clicar("acesso.{data}.log");
    c.r.clicar(MODELO);
    c.r.clicar("Adicionar 2");
    c.ate_guardar("os dois", |l| l.favoritos.len() == 3);
    let l = c.guardada();
    let novos: Vec<_> = l
        .favoritos_em(Some("Produção"))
        .map(|f| &*f.modelo)
        .collect();
    assert_eq!(novos, ["acesso.{data}.log", MODELO]);
}

#[test]
fn a_pasta_que_nao_responde_nao_prende_o_dialogo() {
    let mut c = Cena::nova(&[], &[]);
    c.r.janela.painel.explorador = Explorador::com(|_, _| Err(Falha::SemResposta), || {});
    c.r.clicar("+");
    c.r.clicar("Adicionar vários de uma pasta…");
    c.r.digitar(P);
    c.r.tecla(Key::Enter, Modifiers::NONE);
    c.r.ate_mostrar("O servidor não respondeu.");
    c.r.tecla(Key::Escape, Modifiers::NONE);
    assert!(!c.r.contem("Listar"));
}

const ONTEM: &str = "app.agent.2026-01-01.log";

/// Uma pasta de verdade com o log de ontem aberto, às vésperas da meia-noite.
fn vespera(ao_vivo: bool) -> (tempfile::TempDir, Cena, Arc<Mutex<Dia>>) {
    let pasta = tempfile::tempdir().unwrap();
    std::fs::write(pasta.path().join(ONTEM), "linha de ontem\n").unwrap();
    let p = pasta.path().to_str().unwrap();
    let f = favorito("Loja 01", None, p, MODELO);
    let mut c = Cena::nova(&[Mudanca::Incluir(vec![f])], &[(p, Ok(&[ONTEM]))]);
    let relogio = Arc::new(Mutex::new(Dia::novo(2026, 1, 1).unwrap()));
    let dele = relogio.clone();
    c.r.janela.painel.hoje = Box::new(move || *dele.lock().unwrap());
    c.abrir("Loja 01");
    c.r.ate_mostrar("linha de ontem");
    if ao_vivo {
        c.r.clicar("○ Ao vivo");
        c.r.ate_mostrar("● Ao vivo");
    }
    // Com a barra fechada: o aviso não depende dela.
    c.r.tecla(Key::B, CTRL);
    c.r.quadro(vec![]);
    (pasta, c, relogio)
}

impl Cena {
    fn nasce(&mut self, pasta: &Path, nome: &str) {
        std::fs::write(pasta.join(nome), "linha de hoje\n").unwrap();
        let nomes = vec![ONTEM.to_owned(), nome.to_owned()];
        self.pastas.lock().unwrap().insert(pasta.into(), Ok(nomes));
    }
}

#[test]
fn na_virada_avisa_que_o_log_de_hoje_ja_existe() {
    let (pasta, mut c, relogio) = vespera(true);
    c.nasce(pasta.path(), HOJE);
    for _ in 0..20 {
        c.r.quadro(vec![]);
    }
    assert!(!c.r.contem("O log de hoje já existe"), "ainda é ontem");
    *relogio.lock().unwrap() = dia();
    c.r.ate_mostrar(&format!("O log de hoje já existe: {HOJE}"));
    // A aba não troca sozinha.
    assert!(c.r.contem("linha de ontem") && c.r.janela.abas.len() == 1);
    c.r.clicar("Abrir log de hoje");
    c.r.ate_mostrar("linha de hoje");
    assert_eq!(c.r.janela.abas.len(), 2);
    c.r.quadro(vec![]);
    c.r.janela.ativa = 0;
    c.r.ate_mostrar("linha de ontem");
    assert!(!c.r.contem("O log de hoje já existe"));
}

#[test]
fn fechar_o_aviso_da_virada_vale_ate_o_outro_dia() {
    let (pasta, mut c, relogio) = vespera(true);
    c.nasce(pasta.path(), HOJE);
    *relogio.lock().unwrap() = dia();
    c.r.ate_mostrar("O log de hoje já existe");
    c.r.clicar("Fechar");
    for _ in 0..20 {
        c.r.quadro(vec![]);
    }
    assert!(!c.r.contem("O log de hoje já existe"));
}

#[test]
fn sem_ao_vivo_ou_com_o_relogio_para_tras_nao_ha_aviso() {
    let (pasta, mut c, relogio) = vespera(false);
    c.nasce(pasta.path(), HOJE);
    *relogio.lock().unwrap() = dia();
    for _ in 0..40 {
        c.r.quadro(vec![]);
    }
    assert!(!c.r.contem("O log de hoje já existe"));

    let (pasta, mut c, relogio) = vespera(true);
    c.nasce(pasta.path(), "app.agent.2025-12-31.log");
    *relogio.lock().unwrap() = Dia::novo(2025, 12, 31).unwrap();
    for _ in 0..40 {
        c.r.quadro(vec![]);
    }
    assert!(!c.r.contem("O log de hoje já existe"));
}

#[test]
fn a_virada_nao_confunde_logs_parecidos_nem_inventa_o_que_nao_respondeu() {
    let (pasta, mut c, relogio) = vespera(true);
    c.nasce(pasta.path(), "app.2026-01-02.log");
    *relogio.lock().unwrap() = dia();
    for _ in 0..40 {
        c.r.quadro(vec![]);
    }
    assert!(!c.r.contem("O log de hoje já existe"));
    c.pastas.lock().unwrap().clear();
    for _ in 0..40 {
        c.r.quadro(vec![]);
    }
    assert!(!c.r.contem("O log de hoje já existe"));
}

#[test]
fn os_dez_ultimos_dias_ficam_no_menu() {
    let nomes: Vec<String> = (10..=31)
        .map(|d| format!("app.agent.2025-12-{d}.log"))
        .chain([HOJE.into(), "app.2026-01-01.log".into()])
        .collect();
    let nomes: Vec<&str> = nomes.iter().map(|n| &**n).collect();
    let mut c = um(&[(P, Ok(&nomes))]);
    c.r.ate("a resposta", |r| !r.contem("…"));
    c.menu("Loja 01");
    c.r.clicar("Dias anteriores");
    c.r.ate_mostrar("31/12/2025");
    assert!(c.r.contem("22/12/2025") && !c.r.contem("21/12/2025"));
    assert!(!c.r.contem("01/01/2026"), "é de outro log");
    c.r.clicar("30/12/2025");
    let esperado = Path::new(P).join("app.agent.2025-12-30.log");
    c.r.ate("a aba", |r| {
        let mut abas = r.janela.abas.iter();
        abas.any(|a| a.caminho.as_deref() == Some(&*esperado))
    });
}

#[test]
fn um_clique_so_seleciona_e_enter_abre() {
    let mut c = um(&[(P, Ok(&[HOJE]))]);
    c.r.ate("a resposta", |r| !r.contem("…"));
    let consultas = Arc::new(Mutex::new(0));
    let feitas = consultas.clone();
    c.r.janela.painel.conferente = Conferente::com(
        move |_, cada| {
            *feitas.lock().unwrap() += 1;
            cada(HOJE);
            Ok(())
        },
        || {},
    );
    c.r.ate("a primeira consulta", |_| *consultas.lock().unwrap() == 1);
    // Dois cliques separados não são um clique duplo.
    for _ in 0..2 {
        c.r.clicar("Loja 01");
        c.pausa();
    }
    assert!(c.r.janela.abas[0].livre(), "nada abriu");
    assert_eq!(*consultas.lock().unwrap(), 1, "nem consultou de novo");
    c.r.tecla(Key::Enter, Modifiers::NONE);
    c.r.ate("a aba", |r| {
        r.aba().caminho.as_ref().is_some_and(|c| c.ends_with(HOJE))
    });
    // O teclado volta para o texto.
    c.r.quadro(vec![]);
    assert!(c.r.ctx.memory(|m| m.focused().is_none()));
}

#[test]
fn o_clique_duplo_em_uma_categoria_vale_por_um() {
    let mut c = arvore(&[(P, Ok(&[]))]);
    for recolhida in [true, false] {
        c.abrir("Produção");
        c.r.quadro(vec![]);
        assert_eq!(c.r.contem("Loja 01"), !recolhida);
    }
    // Três cliques em um favorito abrem uma vez só.
    c.abrir("Loja 01");
    c.r.clicar("Loja 01");
    c.r.ate_mostrar("ainda não existe");
    c.r.tecla(Key::Escape, Modifiers::NONE);
    c.pausa();
    assert!(!c.r.contem("ainda não existe"));
}

#[test]
fn o_menu_diz_qual_arquivo_vai_abrir() {
    let f = |n: &str, m: &str| favorito(n, None, P, m);
    let mut c = Cena::nova(
        &[Mudanca::Incluir(vec![
            f("do dia", MODELO),
            f("fixo", "catalina.out"),
        ])],
        &[(P, Ok(&["catalina.out"]))],
    );
    c.menu("do dia");
    assert!(c.r.contem(&format!("Abrir log de hoje ({HOJE})")));
    c.r.tecla(Key::Escape, Modifiers::NONE);
    c.menu("fixo");
    assert!(c.r.contem("Abrir") && !c.r.contem("Abrir log de hoje"));
}

/// `Produção` › `Sul` › `Grupo` › `Loja` › `Caixa`, com um favorito no fundo.
fn fundo() -> Cena {
    Cena::nova(
        &[
            categoria("Produção", None),
            categoria("Sul", Some("Produção")),
            categoria("Grupo", Some("Sul")),
            categoria("Loja", Some("Grupo")),
            categoria("Caixa", Some("Loja")),
            categoria("Outra", None),
            Mudanca::Incluir(vec![favorito("Loja 01", Some("Caixa"), P, MODELO)]),
        ],
        &[(P, Ok(&[HOJE]))],
    )
}

/// A 0.1.0 só criava dois níveis, mas alguém pode usar as duas versões com a mesma lista.
#[test]
fn uma_lista_com_mais_niveis_aparece_inteira_e_nao_perde_nada() {
    let mut c = fundo();
    c.r.ate_mostrar("Loja 01");
    let antes = c.guardada();
    for nome in ["Produção", "Sul", "Grupo", "Loja", "Caixa"] {
        assert!(c.r.onde(nome).is_some(), "{nome}");
    }
    let x = |c: &Cena, n: &str| c.r.onde(n).unwrap().left();
    assert!(x(&c, "Caixa") > x(&c, "Loja") && x(&c, "Loja") > x(&c, "Grupo"));
    c.menu("Loja 01");
    c.r.clicar("Mover para");
    // A primeira é a da barra.
    c.r.clicar_no("Outra", 1);
    c.ate_guardar("mover", |l| {
        l.favoritos[0].categoria.as_deref() == Some("Outra")
    });
    assert_eq!(c.guardada().categorias, antes.categorias);
}

impl Cena {
    /// Onde está o + de uma categoria.
    fn mais_de(&self, nome: &str) -> Rect {
        let y = self.r.onde(nome).unwrap().center().y;
        let na_linha = |t: &&(String, Rect, Rect)| t.0 == "+" && (t.1.center().y - y).abs() < 6.0;
        self.r.textos.iter().find(na_linha).unwrap().1
    }

    fn clicar_no_mais(&mut self, nome: &str) {
        let pos = self.mais_de(nome).center();
        self.r.quadro(vec![Event::PointerMoved(pos)]);
        self.r.clicar_em(pos);
        self.r.quadro(vec![]);
    }

    fn categoria_chamada(&self, nome: &str) -> Option<Categoria> {
        let l = self.r.janela.painel.lista_atual();
        l.categorias.iter().find(|c| c.nome == nome).cloned()
    }
}

#[test]
fn o_mais_de_cada_categoria_cria_ali_dentro() {
    let mut c = fundo();
    // Em qualquer nível, na mesma coluna.
    let coluna = c.mais_de("Produção").center().x;
    for nome in ["Sul", "Grupo", "Loja", "Caixa", "Outra"] {
        assert!((c.mais_de(nome).center().x - coluna).abs() < 1.0, "{nome}");
    }
    let antes = c.r.janela.painel.lista_atual().clone();
    // Esc não deixa uma vazia, e o clique não recolheu nada.
    c.clicar_no_mais("Caixa");
    c.r.ate_mostrar("Dentro de “Caixa”");
    c.r.digitar("Fundo");
    c.r.tecla(Key::Escape, Modifiers::NONE);
    c.r.quadro(vec![]);
    assert!(!c.r.contem("Nova subcategoria"));
    assert_eq!(*c.r.janela.painel.lista_atual(), antes);
    c.clicar_no_mais("Caixa");
    c.r.digitar("Fundo");
    c.r.tecla(Key::Enter, Modifiers::NONE);
    c.r.ate_mostrar("Fundo");
    let nova = c.categoria_chamada("Fundo").unwrap();
    assert_eq!(nova.dentro_de.as_deref(), Some("Caixa"));
    // Uma recolhida abre, para a nova aparecer.
    c.pausa();
    c.r.clicar("Sul");
    c.r.ate("recolher", |r| r.onde("Grupo").is_none());
    c.clicar_no_mais("Sul");
    c.r.digitar("Irmã");
    c.r.tecla(Key::Enter, Modifiers::NONE);
    c.r.ate_mostrar("Irmã");
    c.ate_guardar("a nova", |l| {
        let dela = |c: &Categoria| c.nome == "Irmã" && c.dentro_de.as_deref() == Some("Sul");
        l.categorias.iter().any(dela) && !l.categoria("Sul").unwrap().recolhida
    });
}

#[test]
fn o_mais_nao_arrasta_e_o_nome_longo_nao_passa_por_baixo() {
    let longo = "Uma categoria com um nome bem comprido, que não cabe na barra";
    let mut c = Cena::nova(
        &[categoria(longo, None), categoria("Outra", None)],
        &[(P, Ok(&[]))],
    );
    let inicio = longo.chars().take(12).collect::<String>();
    let nome =
        c.r.textos
            .iter()
            .find(|t| t.0.starts_with(&inicio))
            .unwrap();
    let mais =
        c.r.textos
            .iter()
            .find(|t| t.0 == "+" && (t.1.center().y - nome.1.center().y).abs() < 6.0);
    let mais = mais.unwrap().1;
    assert!(nome.1.right() <= mais.left(), "{nome:?} {mais:?}");
    let antes = c.r.janela.painel.lista_atual().clone();
    let outra = c.r.onde("Outra").unwrap().center();
    c.r.arrastar(mais.center(), outra);
    assert_eq!(*c.r.janela.painel.lista_atual(), antes);
    // A dica separa este + do de cima.
    c.r.quadro(vec![Event::PointerMoved(mais.center())]);
    for _ in 0..90 {
        c.r.quadro(vec![]);
    }
    assert!(c.r.contem("Adicionar subcategoria"));
}

#[test]
fn mover_uma_categoria_pelo_menu_leva_o_ramo_e_nao_oferece_ela_mesma() {
    let mut c = fundo();
    c.menu("Grupo");
    c.r.clicar("Mover para");
    c.r.ate_mostrar("Nível principal");
    assert!(c.r.contem("Produção › Sul"));
    assert!(!c.r.contem("Sul › Grupo"), "nem ela nem as de dentro");
    c.r.clicar_no("Outra", 1);
    c.ate_guardar("mover", |l| {
        let fora = |id: &str| l.categoria(id).unwrap().dentro_de.clone();
        fora("Grupo").as_deref() == Some("Outra") && fora("Caixa").as_deref() == Some("Loja")
    });
    c.menu("Grupo");
    c.r.clicar("Mover para");
    c.r.clicar("Nível principal");
    c.ate_guardar("voltar", |l| {
        l.categoria("Grupo").unwrap().dentro_de.is_none()
    });
}

#[test]
fn agrupar_junta_as_irmas_escolhidas_em_uma_nova() {
    let mut mudancas = vec![categoria("Produção", None)];
    for n in ["Sul", "Norte", "Leste", "Oeste"] {
        mudancas.push(categoria(n, Some("Produção")));
        let f = favorito(&format!("Log {n}"), Some(n), P, MODELO);
        mudancas.push(Mudanca::Incluir(vec![f]));
    }
    let mut c = Cena::nova(&mudancas, &[(P, Ok(&[HOJE]))]);
    c.menu("Norte");
    c.r.clicar("Agrupar com outras…");
    c.r.ate_mostrar("Agrupar em uma nova subcategoria");
    c.r.digitar("Lojas");
    // Já vem com a que foi clicada. A primeira ocorrência é a da barra.
    c.r.clicar_no("Oeste", 1);
    c.r.tecla(Key::Escape, Modifiers::NONE);
    c.r.quadro(vec![]);
    assert!(c.categoria_chamada("Lojas").is_none());
    c.menu("Norte");
    c.r.clicar("Agrupar com outras…");
    c.r.digitar("Lojas");
    c.r.clicar_no("Oeste", 1);
    c.r.clicar("Agrupar");
    c.ate_guardar("agrupar", |l| l.categorias.len() == 6);
    let l = c.guardada();
    let lojas = c.categoria_chamada("Lojas").unwrap();
    assert_eq!(lojas.dentro_de.as_deref(), Some("Produção"));
    let nomes =
        |de: &str| -> Vec<String> { l.dentro_de(Some(de)).map(|c| c.nome.clone()).collect() };
    assert_eq!(nomes(&lojas.id), ["Norte", "Oeste"]);
    // A nova fica no lugar da primeira.
    assert_eq!(nomes("Produção"), ["Sul", "Lojas", "Leste"]);
    assert_eq!(l.favoritos.len(), 4);
    assert_eq!(l.favoritos_em(Some("Oeste")).count(), 1);
    // Marcar todas serve para muitas de uma vez.
    c.menu("Sul");
    c.r.clicar("Agrupar com outras…");
    c.r.digitar("Tudo");
    c.r.clicar("Marcar todas");
    c.r.tecla(Key::Enter, Modifiers::NONE);
    c.ate_guardar("todas", |l| l.dentro_de(Some("Produção")).count() == 1);
}

#[test]
fn abrir_muitos_logs_pergunta_antes() {
    let pasta = tempfile::tempdir().unwrap();
    let nomes: Vec<String> = (0..12).map(|i| format!("log{i}.out")).collect();
    for n in &nomes {
        std::fs::write(pasta.path().join(n), "x\n").unwrap();
    }
    let p = pasta.path().to_str().unwrap();
    let f = |n: &String| favorito(n, Some("Sul"), p, n);
    let nomes: Vec<&str> = nomes.iter().map(|n| &**n).collect();
    let favoritos = nomes.iter().map(|n| f(&(*n).to_owned())).collect();
    let mut c = Cena::nova(
        &[
            categoria("Produção", None),
            categoria("Sul", Some("Produção")),
            Mudanca::Incluir(favoritos),
        ],
        &[(p, Ok(&nomes))],
    );
    c.menu("Produção");
    c.r.clicar("Abrir todos os de hoje");
    c.r.ate_mostrar("Abrir 12 logs?");
    c.r.clicar("Cancelar");
    c.pausa();
    assert!(c.r.janela.abas[0].livre());
    c.menu("Produção");
    c.r.clicar("Abrir todos os de hoje");
    c.r.clicar("Abrir os 12");
    c.r.ate("abrir", |r| r.janela.abas.len() == 12);
}
