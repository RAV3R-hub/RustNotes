//! Gravar o resultado dos filtros, na janela.

use std::io;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use rustnotes_core::document::Document;
use rustnotes_core::source::{ByteSource, MemSource};

use super::filtros::{gravar, linha, no_periodo, um_dia};
use super::*;
use crate::ui::extrair::{Sistema, Sugestao};

/// Cada leitura grande demora, para dar tempo de ver a gravação.
struct Devagar(MemSource, Duration);

impl ByteSource for Devagar {
    fn len(&self) -> io::Result<u64> {
        self.0.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if buf.len() >= 64 << 10 {
            std::thread::sleep(self.1);
        }
        self.0.read_at(offset, buf)
    }
}

/// 200.000 linhas, com um filtro que aceita metade.
fn devagar(ms: u64) -> Robo {
    let abrir = move |_: &Path| {
        let texto: String = (0..200_000).map(linha).collect();
        let fonte = Devagar(MemSource(texto.into_bytes()), Duration::from_millis(ms));
        Document::from_source(Arc::new(fonte), None)
    };
    let leitura = Leitura::iniciar_com(abrir, || {});
    let mut r = Robo::com_leitura(leitura, Some(Path::new("agente.log")));
    r.filtrar("001000");
    r.ate_mostrar("Filtro: 001000");
    r
}

#[derive(Default)]
struct Visto {
    sugestoes: Vec<(Option<PathBuf>, String)>,
    mostrados: Vec<PathBuf>,
}

impl Robo {
    /// As próximas respostas ao diálogo do Windows, que os testes nunca abrem.
    fn salvar_em(&mut self, respostas: &[Option<&Path>]) -> Arc<Mutex<Visto>> {
        let visto = Arc::new(Mutex::new(Visto::default()));
        let respostas: Vec<_> = respostas.iter().map(|r| r.map(PathBuf::from)).collect();
        let respostas = Mutex::new(respostas.into_iter());
        let (v, w) = (visto.clone(), visto.clone());
        self.janela.sistema = Sistema {
            salvar: Arc::new(move |s: &Sugestao| {
                let mut v = v.lock().unwrap();
                v.sugestoes.push((s.pasta.clone(), s.nome.clone()));
                respostas.lock().unwrap().next().flatten()
            }),
            mostrar: Arc::new(move |p: &Path| w.lock().unwrap().mostrados.push(p.into())),
            abrir_link: Arc::new(|_| panic!("o navegador")),
        };
        visto
    }

    pub(super) fn pedir_para_sair(&mut self) {
        let mut entrada = self.entrada(vec![]);
        let raiz = entrada.viewports.entry(egui::ViewportId::ROOT).or_default();
        raiz.events.push(egui::ViewportEvent::Close);
        self.rodar(entrada);
    }

    pub(super) fn mandou(&self, comando: &egui::ViewportCommand) -> bool {
        self.comandos.contains(comando)
    }
}

fn nomes(pasta: &Path) -> Vec<String> {
    let nome = |e: io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
    let mut nomes: Vec<_> = std::fs::read_dir(pasta).unwrap().map(nome).collect();
    nomes.sort();
    nomes
}

fn ate_a_pasta_ficar(pasta: &Path, esperados: &[&str]) {
    let t = Instant::now();
    while nomes(pasta) != esperados {
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", nomes(pasta));
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn extrair_grava_so_as_linhas_filtradas_e_abre_em_nova_aba() {
    let pasta = tempfile::tempdir().unwrap();
    let origem = pasta.path().join("agente.log");
    std::fs::write(&origem, um_dia()).unwrap();
    let novo = pasta.path().join("agente-filtrado.log");
    let mut r = no_periodo(&origem);
    let visto = r.salvar_em(&[None, Some(&novo)]);

    // Sem filtro, o botão não faz nada.
    r.clicar("Extrair…");
    assert!(visto.lock().unwrap().sugestoes.is_empty());
    r.buscar("n36841");
    r.periodo("10:14", "10:15");
    r.ate_mostrar("120 de ");

    // Desistir do diálogo não grava nada.
    r.clicar("Extrair…");
    r.ate("o diálogo", |_| {
        !visto.lock().unwrap().sugestoes.is_empty()
    });
    r.ate("o fim do diálogo", |r| {
        !r.janela.escolhendo_arquivo.load(Ordering::Relaxed)
    });
    assert_eq!(nomes(pasta.path()), ["agente.log"]);

    r.clicar("Extrair…");
    r.ate_mostrar("Gravadas 120 linhas (");
    assert!(r.contem("em agente-filtrado.log.") && r.contem("Só o trecho do período foi lido."));
    let esperado: String = (36_840..36_960).map(linha).collect();
    assert_eq!(std::fs::read_to_string(&novo).unwrap(), esperado);
    assert_eq!(std::fs::read_to_string(&origem).unwrap(), um_dia());
    assert_eq!(nomes(pasta.path()), ["agente-filtrado.log", "agente.log"]);
    let sugestao = (Some(pasta.path().into()), "agente-filtrado.log".into());
    assert_eq!(
        visto.lock().unwrap().sugestoes,
        [sugestao.clone(), sugestao]
    );

    r.clicar("Mostrar na pasta");
    assert_eq!(visto.lock().unwrap().mostrados, [novo]);
    r.clicar("Abrir em nova aba");
    r.ate("a outra aba", |r| r.onde("120 linhas").is_some());
    assert_eq!((r.janela.abas.len(), r.janela.ativa), (2, 1));
    assert!(r.primeira().contains(" n36840 "));
    r.janela.ativar(&r.ctx.clone(), 0);
    r.ate("a mensagem já cumpriu o papel", |r| !r.contem("Gravadas"));
}

#[test]
fn extrair_recusa_a_origem_e_avisa_quando_nada_passa() {
    let texto = um_dia();
    let origem = gravar(&texto);
    let pasta = tempfile::tempdir().unwrap();
    let novo = pasta.path().join("novo.log");
    let mut r = no_periodo(origem.path());
    r.salvar_em(&[Some(origem.path()), Some(&novo)]);
    r.periodo("10:14", "10:15");
    r.ate_mostrar("120 de ");
    r.clicar("Extrair…");
    r.ate_mostrar("Este arquivo está aberto no RustNotes. Escolha outro nome.");
    r.clicar("Fechar");
    r.ate("fechar", |r| !r.contem("está aberto no RustNotes"));

    r.periodo("05/01/2026", "");
    r.ate_mostrar("Nenhuma linha neste período.");
    r.clicar("Extrair…");
    r.ate_mostrar("Nenhuma linha passou no filtro. Nenhum arquivo foi criado.");
    assert!(nomes(pasta.path()).is_empty());
    assert_eq!(std::fs::read_to_string(origem.path()).unwrap(), texto);
}

#[test]
fn um_arquivo_que_ja_existe_so_e_substituido_com_um_sim() {
    let origem = gravar(&(0..100).map(linha).collect::<String>());
    let pasta = tempfile::tempdir().unwrap();
    let velho = pasta.path().join("velho.log");
    std::fs::write(&velho, "importante").unwrap();
    let mut r = Robo::novo(Some(origem.path()));
    r.salvar_em(&[Some(&velho), Some(&velho)]);
    r.filtrar("n10 ");
    r.ate_mostrar("1 de ");
    r.clicar("Extrair…");
    r.ate_mostrar("velho.log já existe e será substituído.");
    assert!(!r.contem("pela rede"));
    r.clicar("Cancelar");
    r.ate("desistir", |r| !r.contem("já existe"));
    assert_eq!(std::fs::read(&velho).unwrap(), b"importante");
    r.clicar("Extrair…");
    r.clicar("Substituir");
    r.ate_mostrar("Gravada 1 linha (");
    assert_eq!(std::fs::read_to_string(&velho).unwrap(), linha(10));
    assert_eq!(nomes(pasta.path()), ["velho.log"]);
}

#[test]
fn o_que_foi_digitado_vale_ao_extrair() {
    let origem = gravar(&(0..100).map(linha).collect::<String>());
    let pasta = tempfile::tempdir().unwrap();
    let novo = pasta.path().join("novo.log");
    let mut r = Robo::novo(Some(origem.path()));
    r.salvar_em(&[Some(&novo)]);
    r.filtrar("n1");
    r.ate_mostrar("11 de ");
    // Antes da pausa que aplica o filtro.
    r.digitar("0 ");
    r.clicar("Extrair…");
    r.ate_mostrar("Gravada 1 linha (");
    assert_eq!(std::fs::read_to_string(&novo).unwrap(), linha(10));
}

#[test]
fn cancelar_a_gravacao_nao_deixa_nada() {
    let pasta = tempfile::tempdir().unwrap();
    let mut r = devagar(100);
    r.salvar_em(&[Some(&pasta.path().join("novo.log"))]);
    r.clicar("Extrair…");
    r.ate_mostrar("Gravando resultado: ");
    // Uma de cada vez.
    r.clicar("Extrair…");
    r.clicar("Cancelar");
    r.ate_mostrar("Gravação cancelada. O resultado não foi gravado.");
    assert!(!r.contem("Gravando resultado"));
    ate_a_pasta_ficar(pasta.path(), &[]);
}

#[test]
fn se_o_nome_surge_no_meio_pede_outro_sem_refazer() {
    let pasta = tempfile::tempdir().unwrap();
    let (um, dois) = (pasta.path().join("um.log"), pasta.path().join("dois.log"));
    let mut r = devagar(100);
    let visto = r.salvar_em(&[Some(&um), Some(&um), Some(&dois)]);
    r.clicar("Extrair…");
    r.ate_mostrar("Gravando resultado: ");
    std::fs::write(&um, "de outra pessoa").unwrap();
    r.ate_mostrar("Já existe outro arquivo com esse nome.");
    assert_eq!(std::fs::read(&um).unwrap(), b"de outra pessoa");
    // O mesmo nome, de novo: ninguém concordou em substituir.
    r.clicar("Escolher outro nome…");
    r.ate_mostrar("Já existe um arquivo com esse nome.");
    assert_eq!(std::fs::read(&um).unwrap(), b"de outra pessoa");
    r.clicar("Escolher outro nome…");
    r.ate_mostrar("Gravadas 100.000 linhas (");
    assert_eq!(nomes(pasta.path()), ["dois.log", "um.log"]);
    let esperado: String = (0..200_000).step_by(2).map(linha).collect();
    assert!(std::fs::read_to_string(&dois).unwrap() == esperado);
    let segunda = visto.lock().unwrap().sugestoes[1].clone();
    assert_eq!(segunda, (Some(pasta.path().into()), "um.log".into()));
}

#[test]
fn pela_rede_diz_quanto_vai_ler_e_sugere_documentos() {
    let origem = gravar(&(0..5000).map(linha).collect::<String>());
    let pasta = tempfile::tempdir().unwrap();
    let novo = pasta.path().join("novo.log");
    let mut r = Robo::novo(Some(&pela_rede(origem.path())));
    let visto = r.salvar_em(&[Some(&novo), Some(&novo)]);
    r.filtrar("n4999 ");
    r.tecla(Key::Enter, Modifiers::NONE);
    r.ate_mostrar("1 linha filtrada");
    r.clicar("Extrair…");
    r.ate_mostrar("é preciso ler ");
    assert!(r.contem("pela rede") && nomes(pasta.path()).is_empty());
    assert_eq!(visto.lock().unwrap().sugestoes[0].0, None);
    r.clicar("Cancelar");
    r.ate("desistir", |r| !r.contem("é preciso ler"));
    r.clicar("Extrair…");
    r.clicar("Gravar");
    r.ate_mostrar("Gravada 1 linha (");
    assert_eq!(std::fs::read_to_string(&novo).unwrap(), linha(4999));
}

#[test]
fn fechar_a_aba_pergunta_se_cancela_a_gravacao() {
    let pasta = tempfile::tempdir().unwrap();
    let mut r = devagar(200);
    r.salvar_em(&[Some(&pasta.path().join("novo.log"))]);
    r.clicar("Extrair…");
    r.ate_mostrar("Gravando resultado: ");
    r.tecla(Key::W, Modifiers::CTRL);
    r.ate_mostrar("Cancelar a gravação?");
    r.clicar("Continuar gravando");
    r.ate("fechar a pergunta", |r| !r.contem("Cancelar a gravação?"));
    assert!(r.contem("Gravando resultado: "));
    r.tecla(Key::W, Modifiers::CTRL);
    r.clicar("Cancelar gravação e fechar");
    r.ate_mostrar("Abra um arquivo com Ctrl+O");
    ate_a_pasta_ficar(pasta.path(), &[]);
}

#[test]
fn fechar_o_programa_pergunta_se_cancela_a_gravacao() {
    use egui::ViewportCommand::{CancelClose, Close};
    let pasta = tempfile::tempdir().unwrap();
    let mut r = devagar(200);
    r.salvar_em(&[Some(&pasta.path().join("novo.log"))]);
    r.pedir_para_sair();
    assert!(!r.mandou(&CancelClose), "não há nada a perder");
    r.clicar("Extrair…");
    r.ate_mostrar("Gravando resultado: ");
    // Também se a gravação é de uma aba que não aparece.
    let outro = gravar("outro\n");
    r.soltar_arquivos(&[outro.path().into()]);
    r.ate_mostrar("outro");
    r.pedir_para_sair();
    assert!(r.mandou(&CancelClose));
    r.ate_mostrar("Cancelar a gravação?");
    r.comandos.clear();
    r.clicar("Cancelar gravação e fechar");
    assert!(r.mandou(&Close));
    r.comandos.clear();
    r.pedir_para_sair();
    assert!(!r.mandou(&CancelClose));
    ate_a_pasta_ficar(pasta.path(), &[]);
}

#[test]
fn a_gravacao_continua_com_outra_aba_na_tela() {
    let pasta = tempfile::tempdir().unwrap();
    let novo = pasta.path().join("novo.log");
    let mut r = devagar(50);
    r.salvar_em(&[Some(&novo)]);
    r.clicar("Extrair…");
    r.ate_mostrar("Gravando resultado: ");
    let outro = gravar("outro\n");
    r.soltar_arquivos(&[outro.path().into()]);
    r.ate_mostrar("outro");
    r.ate("gravar", |_| novo.exists());
    r.janela.ativar(&r.ctx.clone(), 0);
    r.ate_mostrar("Gravadas 100.000 linhas (");
}

#[test]
fn cancelar_a_descompactacao_cancela_a_gravacao_dela() {
    let pasta = tempfile::tempdir().unwrap();
    let pacotes = tempfile::tempdir().unwrap();
    let texto = linhas_de(200_000);
    let p = sete(pacotes.path(), MEMORIA_COMUM, &[("sub/app.log", &texto)]);
    let mut r = Robo::no_pacote(&p);
    let visto = r.salvar_em(&[Some(&pasta.path().join("novo.log"))]);
    r.filtrar("linha 1");
    r.ate_mostrar("Filtro: linha 1");
    r.clicar("Extrair…");
    r.ate_mostrar("Gravando resultado: ");
    // Até chegar a vez dela, diz que espera.
    r.ate_mostrar("Descompactando: ");
    assert_eq!(visto.lock().unwrap().sugestoes[0].1, "logs-filtrado.log");
    r.clicar("Cancelar descompactação");
    r.ate_mostrar("Descompactação cancelada");
    r.ate_mostrar("Gravação cancelada. O resultado não foi gravado.");
    ate_a_pasta_ficar(pasta.path(), &[]);
}

#[test]
fn extrair_pelo_teclado() {
    let origem = gravar(&(0..100).map(linha).collect::<String>());
    let pasta = tempfile::tempdir().unwrap();
    let novo = pasta.path().join("novo.log");
    let mut r = Robo::novo(Some(origem.path()));
    r.salvar_em(&[Some(&novo)]);
    r.filtrar("n10 ");
    r.ate_mostrar("1 de ");
    // Aa, .*, Período, Campos do log, Limpar filtros e Extrair.
    for _ in 0..6 {
        r.tecla(Key::Tab, Modifiers::NONE);
    }
    r.tecla(Key::Space, Modifiers::NONE);
    r.ate_mostrar("Gravada 1 linha (");
}

#[test]
fn se_o_texto_fecha_com_o_dialogo_aberto_a_janela_avisa() {
    let pasta = tempfile::tempdir().unwrap();
    let pacotes = tempfile::tempdir().unwrap();
    let texto = linhas_de(200_000);
    let p = sete(pacotes.path(), MEMORIA_COMUM, &[("app.log", &texto)]);
    let mut r = Robo::no_pacote(&p);
    let (escolher, espera) = std::sync::mpsc::channel();
    let espera = Mutex::new(espera);
    r.janela.sistema.salvar = Arc::new(move |_| espera.lock().unwrap().recv().ok());
    r.filtrar("linha 1");
    r.ate_mostrar("Filtro: linha 1");
    r.clicar("Extrair…");
    r.clicar("Cancelar descompactação");
    r.ate("fechar o texto", |r| r.aba().leitura.tela().vista.is_none());
    escolher.send(pasta.path().join("novo.log")).unwrap();
    r.ate_mostrar("O texto que seria gravado foi fechado. Nada foi gravado.");
    assert!(nomes(pasta.path()).is_empty());
    // O primeiro aviso é o da descompactação cancelada.
    r.clicar("Fechar");
    r.ate("dispensar", |r| !r.contem("Descompactação cancelada"));
    r.clicar("Fechar");
    r.ate("dispensar", |r| !r.contem("Nada foi gravado."));
}
