use std::cell::Cell;
use std::io::Write;

use super::super::tests::{com_vista, consulta, esperar, nova};
use super::*;

struct Caso {
    pasta: tempfile::TempDir,
    caminho: PathBuf,
    l: Leitura,
    seq: Cell<u64>,
}

const ANTES: Passo = Passo::Caractere(Direcao::Antes);

impl Caso {
    /// Só leitura, como todo arquivo abre.
    fn aberto(texto: &str) -> Self {
        let pasta = tempfile::tempdir().unwrap();
        let caminho = pasta.path().join("a.log");
        std::fs::write(&caminho, texto).unwrap();
        let l = nova();
        l.pedir(Pedido::Visiveis(10));
        l.pedir(Pedido::Abrir(caminho.clone()));
        com_vista(&l, |v| v.total.1);
        Self {
            pasta,
            caminho,
            l,
            seq: Cell::new(0),
        }
    }

    fn novo(texto: &str) -> Self {
        let c = Self::aberto(texto);
        c.l.pedir(Pedido::PermitirEdicao(None));
        com_vista(&c.l, |v| v.edicao.is_some());
        c
    }

    fn mandar(&self, c: Comando) {
        self.seq.set(self.seq.get() + 1);
        self.l.pedir(Pedido::Editar(c, self.seq.get()));
    }

    /// Espera o último comando.
    fn vista(&self) -> Arc<Vista> {
        let atendido = |v: &Vista| v.edicao.is_some_and(|e| e.seq == self.seq.get());
        com_vista(&self.l, atendido)
    }

    fn escrever(&self, t: &str) {
        self.mandar(Comando::Escrever(t.into()));
    }

    fn andar(&self, como: Andada, estende: bool) {
        self.mandar(Comando::Andar { como, estende });
    }

    fn textos(&self) -> Vec<String> {
        self.vista().linhas.iter().map(|l| l.text.clone()).collect()
    }

    fn cursor(&self) -> [(u64, usize); 2] {
        let e = self.vista().edicao.unwrap();
        [e.ancora, e.foco].map(|p| (p.linha, p.caractere))
    }

    fn no_disco(&self) -> String {
        std::fs::read_to_string(&self.caminho).unwrap()
    }

    fn salvar(&self) -> Salvar {
        self.mandar(Comando::Salvar);
        self.resultado()
    }

    fn resultado(&self) -> Salvar {
        let t = esperar(&self.l, |t| {
            t.edicao
                .is_some_and(|e| e.seq == self.seq.get() && !e.salvando)
                && t.salvar.is_some()
        });
        (*t.salvar.unwrap()).clone()
    }

    fn modificado(&self) -> bool {
        self.vista();
        self.l.tela().edicao.unwrap().modificado
    }
}

fn salvo(s: Salvar) -> (String, bool) {
    match s {
        Salvar::Pronto { texto, atencao } => (texto, atencao),
        s => panic!("{s:?}"),
    }
}

#[test]
fn abre_so_para_leitura() {
    let c = Caso::aberto("um\ndois\n");
    assert!(c.l.tela().edicao.is_none());
    c.mandar(Comando::Escrever("x".into()));
    c.mandar(Comando::Salvar);
    c.l.pedir(Pedido::Navegar(Nav::End));
    std::thread::sleep(Duration::from_millis(100));
    let v = c.l.tela().vista.unwrap();
    assert_eq!(v.linhas[0].text, "um");
    assert_eq!(c.no_disco(), "um\ndois\n");
}

#[test]
fn digitar_andar_apagar_e_desfazer() {
    let c = Caso::novo("um\ndois\ntres\n");
    c.escrever("a");
    c.escrever("b");
    assert_eq!(c.textos(), ["abum", "dois", "tres", ""]);
    assert_eq!(c.cursor(), [(0, 2); 2]);
    c.andar(Andada::Linhas(1), false);
    c.escrever("X");
    c.mandar(Comando::Apagar(ANTES));
    c.andar(Andada::Passo(Passo::Linha(Direcao::Depois)), false);
    c.escrever("\n");
    assert_eq!(c.textos(), ["abum", "dois", "", "tres", ""]);
    assert!(c.modificado());
    for _ in 0..8 {
        c.mandar(Comando::Desfazer);
    }
    assert_eq!(c.textos(), ["um", "dois", "tres", ""]);
    assert!(!c.modificado());
    for _ in 0..8 {
        c.mandar(Comando::Refazer);
    }
    assert_eq!(c.textos(), ["abum", "dois", "", "tres", ""]);
    assert_eq!(c.no_disco(), "um\ndois\ntres\n");
}

#[test]
fn subir_e_descer_mantem_a_coluna() {
    let c = Caso::novo("\tabcdef\nab\n\nabcdefgh\n");
    c.andar(Andada::Passo(Passo::Linha(Direcao::Depois)), false);
    assert_eq!(c.cursor()[1], (0, 7));
    c.andar(Andada::Linhas(1), false);
    assert_eq!(c.cursor()[1], (8, 2));
    c.andar(Andada::Linhas(1), true);
    assert_eq!(c.cursor(), [(8, 2), (11, 0)]);
    // A tabulação ocupa quatro colunas.
    c.andar(Andada::Linhas(1), false);
    assert_eq!(c.cursor()[1], (12, 8));
    c.andar(Andada::Passo(Passo::Texto(Direcao::Depois)), false);
    assert_eq!(c.cursor()[1], (21, 0));
}

#[test]
fn a_selecao_vira_cursor_nas_pontas() {
    let c = Caso::novo("um dois\n");
    c.andar(Andada::Passo(Passo::Palavra(Direcao::Depois)), true);
    assert_eq!(c.cursor(), [(0, 0), (0, 3)]);
    c.andar(Andada::Passo(ANTES), false);
    assert_eq!(c.cursor(), [(0, 0); 2]);
    c.mandar(Comando::SelecionarTudo);
    c.escrever("z");
    assert_eq!(c.textos(), ["z"]);
}

#[test]
fn a_tela_segue_o_cursor() {
    let texto: String = (0..1000).map(|i| format!("linha {i}\n")).collect();
    let c = Caso::novo(&texto);
    for _ in 0..12 {
        c.andar(Andada::Linhas(1), false);
    }
    let v = c.vista();
    assert_eq!(v.linhas[0].text, "linha 3");
    assert_eq!(v.linhas[9].text, "linha 12");
    c.andar(Andada::Paginas(1), false);
    assert_eq!(c.vista().linhas[0].text, "linha 12");
    c.andar(Andada::Passo(Passo::Texto(Direcao::Depois)), false);
    let v = c.vista();
    assert_eq!((v.topo, &*v.linhas[9].text), (v.topo_do_fim, ""));
    // Longe da tela, digitar traz de volta.
    c.l.pedir(Pedido::Navegar(Nav::Start));
    c.escrever("fim");
    assert_eq!(c.vista().linhas[9].text, "fim");
    assert_eq!(c.vista().total, (1001, true));
}

#[test]
fn o_clique_de_uma_tela_antiga_vai_para_o_lugar_certo() {
    let c = Caso::novo("um\ndois\ntres\n");
    let versao = c.vista().versao;
    c.escrever("linha nova\n");
    let ponto = |linha, caractere| Ponto { linha, caractere };
    let faixa = Faixa {
        de: ponto(3, 1),
        ate: ponto(3, 3),
        linhas_inteiras: false,
    };
    let m = Marcado {
        faixa,
        ao_contrario: true,
        versao,
    };
    c.mandar(Comando::Selecionar(m));
    assert_eq!(c.cursor(), [(14, 3), (14, 1)]);
    let faixa = Faixa {
        linhas_inteiras: true,
        ..faixa
    };
    c.mandar(Comando::Selecionar(Marcado { faixa, ..m }));
    c.mandar(Comando::Apagar(ANTES));
    assert_eq!(c.textos(), ["linha nova", "um", "tres", ""]);
}

#[test]
fn copiar_recortar_e_colar() {
    let c = Caso::novo("um\ndois\ntres\n");
    c.andar(Andada::Linhas(1), true);
    // O que vem depois espera o recorte chegar à área de transferência.
    c.mandar(Comando::Recortar);
    c.escrever("X");
    assert_eq!(c.textos(), ["Xdois", "tres", ""]);
    let copiado = || {
        let t = Instant::now();
        loop {
            if let Some(s) = c.l.pegar_copiado() {
                return s.replace("\r\n", "\n");
            }
            assert!(t.elapsed() < Duration::from_secs(10));
        }
    };
    assert_eq!(copiado(), "um\n");
    c.mandar(Comando::Colar("a\r\nb".into()));
    assert_eq!(c.textos(), ["Xa", "bdois", "tres", ""]);
    c.mandar(Comando::Desfazer);
    c.mandar(Comando::Desfazer);
    c.mandar(Comando::Desfazer);
    assert_eq!(c.textos(), ["um", "dois", "tres", ""]);
    // Sem nada selecionado, nada muda.
    c.andar(Andada::Passo(Passo::Texto(Direcao::Antes)), false);
    c.mandar(Comando::Recortar);
    c.mandar(Comando::Copiar);
    assert!(!c.modificado());
}

#[test]
fn salva_e_continua_editando() {
    let c = Caso::novo("um\ndois\n");
    c.escrever("zero\n");
    assert_eq!(salvo(c.salvar()), ("a.log foi salvo.".into(), false));
    assert_eq!(c.no_disco(), "zero\num\ndois\n");
    assert!(!c.modificado());
    let v = c.vista();
    assert!(!v.mudou && v.edicao.is_some());
    c.mandar(Comando::Desfazer);
    assert!(c.modificado());
    assert_eq!(c.textos(), ["um", "dois", ""]);
    assert!(c.l.tela().salvar.is_none(), "a mensagem ficou velha");
    c.escrever("a");
    c.salvar();
    assert_eq!(c.no_disco(), "aum\ndois\n");
    let texto = salvo(c.salvar()).0;
    assert!(texto.contains("Não há alterações"), "{texto}");
    let arquivos = std::fs::read_dir(c.pasta.path()).unwrap().count();
    assert_eq!(arquivos, 1);
}

/// Ninguém pode perder o que digitou enquanto um arquivo pequeno era salvo.
#[test]
fn digitar_durante_o_salvamento() {
    let c = Caso::novo(&"linha\n".repeat(500_000));
    let mut certo = String::new();
    for i in 0..40 {
        let t = format!("{i} ");
        certo += &t;
        c.escrever(&t);
        if i % 10 == 5 {
            c.mandar(Comando::Salvar);
        }
    }
    assert_eq!(c.textos()[0], format!("{certo}linha"));
    c.salvar();
    assert!(c.no_disco().starts_with(&format!("{certo}linha\n")));
}

#[test]
fn salvar_como_passa_para_o_arquivo_novo() {
    let c = Caso::novo("um\n");
    c.escrever("zero\n");
    let outro = c.pasta.path().join("b.log");
    c.mandar(Comando::SalvarComo(outro.clone()));
    assert_eq!(salvo(c.resultado()).0, "b.log foi salvo.");
    assert_eq!(c.no_disco(), "um\n");
    assert_eq!(std::fs::read_to_string(&outro).unwrap(), "zero\num\n");
    let v = c.vista();
    assert!(v.caminho == outro && !c.modificado());
    c.escrever("mais ");
    c.salvar();
    assert_eq!(std::fs::read_to_string(&outro).unwrap(), "zero\nmais um\n");

    // Um arquivo que já existe só é substituído se alguém concordar.
    let terceiro = c.pasta.path().join("c.log");
    std::fs::write(&terceiro, "antigo").unwrap();
    c.mandar(Comando::SalvarComo(terceiro.clone()));
    assert!(matches!(c.resultado(), Salvar::Confirmar { .. }));
    assert_eq!(std::fs::read_to_string(&terceiro).unwrap(), "antigo");
    c.l.pedir(Pedido::CancelarSalvar);
    esperar(&c.l, |t| t.salvar.is_none());
    c.mandar(Comando::SalvarComo(terceiro.clone()));
    assert!(matches!(c.resultado(), Salvar::Confirmar { .. }));
    c.l.pedir(Pedido::ConfirmarSalvar);
    com_vista(&c.l, |v| v.caminho == terceiro);
    assert_eq!(
        std::fs::read_to_string(&terceiro).unwrap(),
        "zero\nmais um\n"
    );
}

#[test]
fn o_mesmo_nome_em_salvar_como_e_salvar() {
    let c = Caso::novo("um\n");
    c.escrever("zero ");
    let mesmo = c.pasta.path().join("A.LOG");
    c.mandar(Comando::SalvarComo(mesmo));
    assert!(!salvo(c.resultado()).1);
    assert_eq!(c.no_disco(), "zero um\n");
}

#[test]
fn log_que_cresceu_pergunta_antes_e_guarda_as_linhas_novas() {
    let c = Caso::novo("um\n");
    c.escrever("zero\n");
    c.vista();
    let mut f = std::fs::OpenOptions::new();
    let mut f = f.append(true).open(&c.caminho).unwrap();
    f.write_all(b"dois\n").unwrap();
    drop(f);
    let v = com_vista(&c.l, |v| v.edicao.is_some_and(|e| e.novas_no_disco == 5));
    assert!(!v.mudou && v.linhas.len() == 3);
    let Salvar::Confirmar { texto, .. } = c.salvar() else {
        panic!("não perguntou");
    };
    assert!(texto.contains("5 bytes"), "{texto}");
    assert_eq!(c.no_disco(), "um\ndois\n");
    c.l.pedir(Pedido::ConfirmarSalvar);
    let t = esperar(&c.l, |t| t.edicao.is_some_and(|e| !e.modificado));
    assert!(salvo((*t.salvar.unwrap()).clone()).1);
    assert_eq!(c.no_disco(), "zero\num\ndois\n");
    com_vista(&c.l, |v| v.linhas.len() == 4 && !v.mudou);
}

#[test]
fn log_trocado_nao_e_sobrescrito_e_o_texto_escrito_continua() {
    let c = Caso::novo("um\ndois\n");
    c.escrever("escrito\n");
    c.vista();
    std::fs::rename(&c.caminho, c.caminho.with_extension("1")).unwrap();
    std::fs::write(&c.caminho, "log do dia seguinte\n").unwrap();
    com_vista(&c.l, |v| v.mudou);
    let s = c.salvar();
    assert!(
        matches!(
            s,
            Salvar::Erro {
                outro_nome: true,
                ..
            }
        ),
        "{s:?}"
    );
    assert_eq!(c.no_disco(), "log do dia seguinte\n");
    assert!(c.modificado());
    let outro = c.pasta.path().join("b.log");
    c.mandar(Comando::SalvarComo(outro.clone()));
    c.resultado();
    assert_eq!(
        std::fs::read_to_string(outro).unwrap(),
        "escrito\num\ndois\n"
    );
}

#[test]
fn log_esvaziado_nao_leva_o_que_foi_escrito() {
    let c = Caso::novo(&"linha\n".repeat(1000));
    c.escrever("escrito por mim\n");
    c.vista();
    std::fs::write(&c.caminho, "").unwrap();
    com_vista(&c.l, |v| v.mudou);
    let s = c.salvar();
    assert!(
        matches!(
            s,
            Salvar::Erro {
                outro_nome: false,
                ..
            }
        ),
        "{s:?}"
    );
    assert_eq!(c.no_disco(), "");
    // Ainda dá para copiar o que foi escrito.
    c.andar(Andada::Passo(Passo::Texto(Direcao::Antes)), false);
    c.andar(Andada::Linhas(1), true);
    c.mandar(Comando::Copiar);
    let t = Instant::now();
    let copiado = loop {
        if let Some(s) = c.l.pegar_copiado() {
            break s;
        }
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "{:?}",
            c.l.tela().aviso
        );
    };
    assert_eq!(copiado.replace("\r\n", "\n"), "escrito por mim\n");
    // E não o que não existe mais.
    c.mandar(Comando::SelecionarTudo);
    c.mandar(Comando::Recortar);
    let t = esperar(&c.l, |t| t.aviso.is_some());
    assert!(t.aviso.unwrap().contains("Nada foi copiado"));
    assert_eq!(c.textos()[0], "escrito por mim");
}

#[test]
fn com_filtro_nao_edita() {
    let c = Caso::aberto("um\ndois\ntres\n");
    c.l.pedir(Pedido::Filtrar(consulta("dois")));
    com_vista(&c.l, |v| v.filtro.as_ref().is_some_and(|f| f.terminou));
    c.l.pedir(Pedido::PermitirEdicao(None));
    let t = esperar(&c.l, |t| t.aviso.is_some());
    assert!(t.aviso.unwrap().contains("Limpe os filtros") && t.edicao.is_none());
    c.l.pedir(Pedido::LimparFiltros);
    c.l.pedir(Pedido::PermitirEdicao(None));
    com_vista(&c.l, |v| v.edicao.is_some());
    c.escrever("dois de novo\n");
    c.l.pedir(Pedido::Filtrar(consulta("dois")));
    // O filtro lê o texto como ele está agora.
    let v = com_vista(&c.l, |v| {
        v.filtro.as_ref().is_some_and(|f| f.terminou) && v.linhas.len() == 2
    });
    assert_eq!(v.linhas[0].text, "dois de novo");
    c.escrever("perdido");
    c.mandar(Comando::Desfazer);
    c.vista();
    assert!(c.l.tela().aviso.unwrap().contains("Limpe os filtros"));
    c.l.pedir(Pedido::LimparFiltros);
    com_vista(&c.l, |v| v.filtro.is_none() && v.linhas.len() == 5);
    c.salvar();
    assert_eq!(c.no_disco(), "dois de novo\num\ndois\ntres\n");
}

#[test]
fn a_busca_acompanha_o_texto() {
    let c = Caso::novo("alfa\nbeta\n");
    c.l.pedir(Pedido::Buscar(consulta("beta")));
    let achadas = |n| {
        com_vista(&c.l, |v| {
            let b = v.busca.as_ref();
            b.is_some_and(|b| b.terminou && b.total == n)
        })
    };
    achadas(1);
    c.escrever("beta\nbeta\n");
    achadas(3);
    c.l.pedir(Pedido::Navegar(Nav::Start));
    c.l.pedir(Pedido::Proxima);
    com_vista(&c.l, |v| v.atual == Some(0));
    c.l.pedir(Pedido::Proxima);
    com_vista(&c.l, |v| v.atual == Some(5));
    // O cursor vai junto: o que for digitado entra na linha encontrada.
    assert_eq!(c.cursor(), [(5, 0); 2]);
    c.escrever("a ");
    assert_eq!(c.textos()[..3], ["beta", "a beta", "alfa"]);
    c.l.pedir(Pedido::Proxima);
    com_vista(&c.l, |v| v.atual == Some(17));
}

#[test]
fn encerrar_descarta_e_volta_a_acompanhar() {
    let c = Caso::novo("um\n");
    c.l.pedir(Pedido::AoVivo(true));
    c.l.pedir(Pedido::Codificacao(TextEncoding::Windows1252));
    c.escrever("zero é\n");
    let v = c.vista();
    assert_eq!(
        (v.ao_vivo, v.codificacao),
        (AoVivo::Desligado, TextEncoding::Utf8)
    );
    c.l.pedir(Pedido::EncerrarEdicao);
    let v = com_vista(&c.l, |v| v.edicao.is_none());
    assert_eq!(v.linhas.len(), 1);
    assert_eq!(c.no_disco(), "um\n");
    c.l.pedir(Pedido::AoVivo(true));
    com_vista(&c.l, |v| v.ao_vivo == AoVivo::Ligado);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&c.caminho)
        .unwrap()
        .write_all(b"dois\n")
        .unwrap();
    com_vista(&c.l, |v| v.linhas.len() == 2);
}

#[test]
fn recarregar_sai_da_edicao() {
    let c = Caso::novo("um\n");
    c.escrever("zero\n");
    c.vista();
    c.l.pedir(Pedido::Recarregar);
    let v = com_vista(&c.l, |v| v.edicao.is_none());
    assert_eq!(v.linhas[0].text, "um");
    esperar(&c.l, |t| t.edicao.is_none());
}

#[test]
fn o_que_nao_cabe_na_codificacao_e_recusado() {
    let c = Caso::aberto("");
    std::fs::write(&c.caminho, b"cora\xE7\xE3o\n").unwrap();
    c.l.pedir(Pedido::Recarregar);
    com_vista(&c.l, |v| v.codificacao == TextEncoding::Windows1252);
    c.l.pedir(Pedido::PermitirEdicao(None));
    c.escrever("日");
    c.vista();
    assert!(c.l.tela().aviso.unwrap().contains("Windows-1252"));
    assert!(!c.modificado());
    c.escrever("é");
    c.vista();
    assert!(c.l.tela().aviso.is_none());
    c.salvar();
    assert_eq!(std::fs::read(&c.caminho).unwrap(), b"\xE9cora\xE7\xE3o\n");
}

/// O salvamento só começa depois do recorte: antes, ele gravaria o texto que está saindo.
#[test]
fn confirmar_durante_um_recorte_espera_o_recorte() {
    let c = Caso::novo(&format!("{}fim\n", "recortada\n".repeat(600_000)));
    let outro = c.pasta.path().join("b.log");
    std::fs::write(&outro, "antigo").unwrap();
    c.mandar(Comando::SalvarComo(outro.clone()));
    assert!(matches!(c.resultado(), Salvar::Confirmar { .. }));
    c.mandar(Comando::SelecionarTudo);
    c.andar(Andada::Linhas(-1), true);
    c.vista();
    c.mandar(Comando::Recortar);
    c.l.pedir(Pedido::ConfirmarSalvar);
    com_vista(&c.l, |v| v.caminho == outro);
    esperar(&c.l, |t| t.edicao.is_some_and(|e| !e.salvando));
    let salvo = std::fs::read_to_string(&outro).unwrap();
    assert!(salvo == "fim\n", "{} bytes", salvo.len());
    assert!(!c.modificado());
    c.mandar(Comando::Desfazer);
    let v = c.vista();
    assert_eq!(
        (v.linhas[0].text.as_str(), v.total.0),
        ("recortada", 600_001)
    );
}

#[test]
fn salvar_como_recusa_o_arquivo_de_outra_aba() {
    let c = Caso::novo("um\n");
    let outra = Caso::aberto("de outra aba\n");
    c.escrever("zero ");
    c.mandar(Comando::SalvarComo(outra.caminho.clone()));
    let Salvar::Erro { texto, outro_nome } = c.resultado() else {
        panic!("não recusou");
    };
    assert!(
        texto.contains("está aberto no RustNotes") && outro_nome,
        "{texto}"
    );
    assert_eq!(outra.no_disco(), "de outra aba\n");
    assert!(c.modificado());
}
