use std::sync::atomic::{AtomicBool, AtomicUsize};

use sevenz_rust2::encoder_options::{EncoderOptions, PpmdOptions};
use sevenz_rust2::{
    ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, SourceReader,
};

use super::*;
use crate::pacote::sete::{self, Parte};
use crate::pacote::temporario::Local;
use crate::source::MemSource;

const GB: u64 = 1 << 30;

macro_rules! amostra {
    ($nome:literal) => {
        &include_bytes!(concat!("sete/", $nome))[..]
    };
}

/// Um pacote sólido: todos os arquivos em um bloco só.
fn solido(entradas: &[(&str, &[u8])], metodos: Vec<EncoderConfiguration>) -> Vec<u8> {
    let mut w = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    w.set_content_methods(metodos);
    let nomes = entradas.iter().map(|e| ArchiveEntry::new_file(e.0));
    let textos = entradas.iter().map(|e| SourceReader::new(e.1));
    w.push_archive_entries(nomes.collect(), textos.collect())
        .unwrap();
    w.finish().unwrap().into_inner()
}

fn lzma2(entradas: &[(&str, &[u8])]) -> Vec<u8> {
    solido(entradas, vec![EncoderMethod::LZMA2.into()])
}

fn ppmd(memoria: u32, texto: &[u8]) -> Vec<u8> {
    let o = EncoderOptions::Ppmd(PpmdOptions::from_order_memory_size(6, memoria));
    let metodo = EncoderConfiguration::new(EncoderMethod::PPMD).with_options(o);
    solido(&[("a.log", texto)], vec![metodo])
}

/// Abre a lista com os temporários em uma pasta do teste.
fn na_pasta(bytes: &[u8]) -> (tempfile::TempDir, tempfile::NamedTempFile, Pacote) {
    let (f, mut p) = lista(bytes);
    let dir = tempfile::tempdir().unwrap();
    p.local = Local::novo(dir.path().join("t"));
    (dir, f, p)
}

fn temporarios(p: &Pacote) -> Vec<String> {
    let Ok(pasta) = std::fs::read_dir(&p.local.pasta) else {
        return Vec::new();
    };
    let nome = |e: io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
    pasta.map(nome).collect()
}

fn indice(p: &Pacote, nome: &str) -> usize {
    p.entradas().iter().position(|e| e.nome == nome).unwrap()
}

fn recusa(p: &Pacote, i: usize) -> String {
    p.abrir(i).err().expect("abriu").to_string()
}

fn linhas(de: &str) -> Vec<String> {
    (0..200).map(|i| format!("linha {i} de {de}")).collect()
}

#[test]
fn abre_os_metodos_comuns() {
    for (nome, bytes) in [
        ("lzma2", amostra!("lzma2.7z")),
        ("lzma", amostra!("lzma.7z")),
        ("ppmd", amostra!("ppmd.7z")),
        ("bzip2", amostra!("bzip2.7z")),
        ("bcj", amostra!("bcj.7z")),
        ("copy", amostra!("copy.7z")),
    ] {
        let (_dir, _f, p) = na_pasta(bytes);
        assert_eq!(p.unica(), Some(0), "{nome}");
        assert_eq!(p.entradas()[0].tamanho, Some(3090));
        let mut d = p.abrir(0).unwrap();
        assert_eq!(tudo(&mut d), linhas("um"), "{nome}");
        assert_eq!(d.line_count(), (200, true));
        assert_eq!(d.dano(), None, "{nome}");
        assert!(d.em_pacote() && d.parece_texto() && !d.em_rede());
        assert_eq!(temporarios(&p).len(), 1);
        drop(d);
        assert!(temporarios(&p).is_empty(), "{nome}");
    }
}

#[test]
fn escolhe_no_pacote_solido() {
    let (_dir, _f, p) = na_pasta(amostra!("solido.7z"));
    assert_eq!(p.unica(), None);
    let pasta = indice(&p, "pasta");
    assert_eq!(p.entradas()[pasta].impedimento, Some(Impedimento::Pasta));
    assert!(p.preparo(pasta).unwrap().is_none());
    for (nome, de) in [
        ("um.log", "um"),
        ("dois.log", "dois"),
        ("três.log", "três"),
        ("pasta/um.log", "um"),
    ] {
        let i = indice(&p, nome);
        let mut d = p.abrir(i).unwrap();
        assert_eq!(tudo(&mut d), linhas(de), "{nome}");
        assert_eq!(d.dano(), None);
    }
    // Ordem no pacote: dois, pasta/um, três, um.
    let antes = |n| p.preparo(indice(&p, n)).unwrap().unwrap().anteriores;
    assert_eq!(antes("dois.log"), 0);
    assert_eq!(antes("três.log"), 3490 + 3090);
    // Vazio: não há o que extrair.
    let vazio = indice(&p, "vazio.log");
    assert_eq!(p.preparo(vazio).unwrap(), None);
    assert_eq!(p.abrir(vazio).unwrap().len(), 0);
    assert!(temporarios(&p).is_empty());
}

#[test]
fn equivale_ao_arquivo_comum() {
    let texto = log(200_000);
    let comum = gravar(texto.as_bytes());
    let mut comum = Document::open(comum.path()).unwrap();
    let outro = log(1000);
    let (_dir, _f, p) = na_pasta(&lzma2(&[
        ("antes.log", outro.as_bytes()),
        ("a.log", texto.as_bytes()),
        ("depois.log", outro.as_bytes()),
    ]));
    let mut d = p.abrir(1).unwrap();
    for d in [&mut d, &mut comum] {
        d.set_filter(padrao("erro"));
        d.set_search(padrao("tempo=9"));
        terminar(d);
    }
    let pronto = |d: &Document| {
        let ok = |a: Option<crate::tarefas::Andamento>| a.is_some_and(|a| a.terminou);
        ok(d.filter_status()) && ok(d.search_status())
    };
    esperar("filtro", || {
        d.acompanhar().unwrap();
        pronto(&d) && pronto(&comum)
    });
    assert_eq!(d.len(), comum.len());
    assert_eq!(d.line_count(), comum.line_count());
    assert_eq!(d.filter_status(), comum.filter_status());
    assert_eq!(d.search_status(), comum.search_status());
    let fim = d.end_top(30).unwrap();
    assert_eq!(d.rows(fim, 30).unwrap(), comum.rows(fim, 30).unwrap());
    assert_eq!(d.dano(), None);
}

#[test]
fn senha_metodo_e_atalho_tem_o_motivo_certo() {
    let (_dir, _f, p) = na_pasta(amostra!("senha.7z"));
    let i = indice(&p, "um.log");
    assert_eq!(p.entradas()[i].impedimento, Some(Impedimento::Senha));
    assert_eq!(recusa(&p, i), "protegido por senha");
    assert!(erro(amostra!("senha-na-lista.7z")).contains("senha"));
    let (_dir, _f, p) = na_pasta(amostra!("deflate.7z"));
    assert_eq!(recusa(&p, 0), "compressão não suportada");

    let mut w = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    for (nome, atributos) in [
        ("atalho-do-windows", 0x400),
        ("atalho-do-linux", 0xA1FF_8000),
    ] {
        let mut e = ArchiveEntry::new_file(nome);
        e.has_windows_attributes = true;
        e.windows_attributes = atributos;
        w.push_archive_entry(e, Some(&b"../segredo"[..])).unwrap();
    }
    let (_dir, _f, p) = na_pasta(&w.finish().unwrap().into_inner());
    assert_eq!(recusa(&p, 0), "atalho");
    assert_eq!(recusa(&p, 1), "atalho");
}

#[test]
fn partes_e_cortes_explicam_que_falta_o_fim() {
    let dir = tempfile::tempdir().unwrap();
    for (nome, bytes) in [
        ("log.7z.001", amostra!("partes.7z.001")),
        ("log.7z.002", amostra!("partes.7z.002")),
    ] {
        let f = dir.path().join(nome);
        std::fs::write(&f, bytes).unwrap();
        let e = abrir(&f).err().expect("abriu").to_string();
        assert!(e.contains("dividido"), "{nome}: {e}");
    }
    let inteiro = amostra!("solido.7z");
    for n in [6, 20, 32, 100, inteiro.len() - 1] {
        let e = erro(&inteiro[..n]);
        assert!(e.contains("fica no final"), "{n}: {e}");
    }
    // Uma parte só, com tudo dentro, é um pacote comum.
    let f = dir.path().join("um.7z.001");
    std::fs::write(&f, amostra!("lzma2.7z")).unwrap();
    assert!(matches!(abrir(&f), Ok(Conteudo::Lista(_))));
}

#[test]
fn soma_errada_mostra_o_texto_com_aviso() {
    // Sem compressão, um byte trocado só aparece na conferência.
    for alvo in [0, 1] {
        let copia = vec![EncoderMethod::COPY.into()];
        let mut z = solido(&[("a.log", b"um\ndois\n"), ("b.log", b"3\n4\n")], copia);
        let (de, para) = [(b"dois", b"DOIS"), (b"3\n4\n", b"3\n5\n")][alvo];
        assert_eq!(trocar(&mut z, de, para), 1);
        let (_dir, _f, p) = na_pasta(&z);
        let mut d = p.abrir(alvo).unwrap();
        let esperado = [["um", "DOIS"], ["3", "5"]][alvo];
        assert_eq!(tudo(&mut d), esperado);
        assert!(d.dano().unwrap().contains("não confere"), "{:?}", d.dano());
    }
}

#[test]
fn trecho_danificado_mostra_o_que_deu() {
    let texto = log(200_000);
    let mut z = lzma2(&[("a.log", texto.as_bytes())]);
    let meio = z.len() / 2;
    z[meio..meio + 64].fill(0xA5);
    let (_dir, _f, p) = na_pasta(&z);
    let mut d = p.abrir(0).unwrap();
    terminar(&mut d);
    assert!(d.dano().is_some());
    assert!(d.len() > 100_000 && d.len() <= texto.len() as u64);
    assert_eq!(textos(&d, 0, 2), texto.lines().take(2).collect::<Vec<_>>());
}

/// Troca o tamanho declarado, que na lista sem compressão aparece como `80 6D` (109 em 2 bytes).
fn com_tamanho(texto: &[u8], novo: u8) -> Vec<u8> {
    let mut z = solido(&[("a.log", texto)], vec![EncoderMethod::LZMA2.into()]);
    let len = z.len();
    let lista = 32 + u64::from_le_bytes(z[12..20].try_into().unwrap()) as usize;
    let mut trocados = 0;
    for i in lista..len {
        // `kCodersUnPackSize`, seguido do tamanho.
        if z[i] == 0x0C && z[i + 1] == texto.len() as u8 {
            z[i + 1] = novo;
            trocados += 1;
        }
    }
    assert_eq!(trocados, 1);
    let soma = crc32fast::hash(&z[lista..]);
    z[28..32].copy_from_slice(&soma.to_le_bytes());
    let soma = crc32fast::hash(&z[12..32]);
    z[8..12].copy_from_slice(&soma.to_le_bytes());
    z
}

#[test]
fn tamanho_declarado_falso_nao_engana() {
    let texto = "linha curta\n".repeat(8);
    for (novo, limite) in [(60, 60), (120, 96)] {
        let (_dir, _f, p) = na_pasta(&com_tamanho(texto.as_bytes(), novo));
        assert_eq!(p.entradas()[0].tamanho, Some(novo.into()));
        let mut d = p.abrir(0).unwrap();
        terminar(&mut d);
        assert!(d.len() <= limite, "{}", d.len());
        assert!(d.dano().is_some(), "{novo}");
    }
}

/// A extração já ocupa dezenas de MB: o cache cede o lugar.
#[test]
fn extraido_guarda_pouco_na_memoria() {
    let texto = "uma linha qualquer do log\n".repeat(400_000);
    let copia = vec![EncoderMethod::COPY.into()];
    let (_dir, _f, p) = na_pasta(&solido(&[("a.log", texto.as_bytes())], copia));
    let mut d = p.abrir(0).unwrap();
    terminar(&mut d);
    for pos in (0..d.len()).step_by(100_000) {
        d.rows(pos, 50).unwrap();
    }
    let guardado = d.no_cache();
    assert!((1 << 20..=2 << 20).contains(&guardado), "{guardado}");
}

#[test]
fn muita_memoria_so_com_confirmacao() {
    let z = ppmd(80 << 20, b"um\ndois\n");
    let (_dir, _f, p) = na_pasta(&z);
    let preparo = p.preparo(0).unwrap().unwrap();
    assert!(preparo.pergunta());
    assert!((80 << 20..90 << 20).contains(&preparo.memoria));
    assert!(recusa(&p, 0).contains("confirma"));
    assert!(temporarios(&p).is_empty());
    let mut d = p.abrir_confirmado(0, &preparo).unwrap();
    assert_eq!(tudo(&mut d), ["um", "dois"]);

    // O pacote mudou para um que exige mais do que foi aceito.
    let menos = Preparo {
        memoria: 70 << 20,
        ..preparo
    };
    assert!(p.abrir_confirmado(0, &menos).is_err());

    let (_dir, _f, p) = na_pasta(&ppmd(60 << 20, b"um\n"));
    assert!(!p.preparo(0).unwrap().unwrap().pergunta());
}

#[test]
fn na_rede_so_com_confirmacao() {
    let texto = log(100_000);
    let f = gravar(&lzma2(&[("a.log", texto.as_bytes())]));
    let Ok(Conteudo::Lista(mut p)) = abrir_como(f.path(), true) else {
        panic!()
    };
    let dir = tempfile::tempdir().unwrap();
    p.local = Local::novo(dir.path().into());
    let preparo = p.preparo(0).unwrap().unwrap();
    assert!(preparo.pergunta() && preparo.rede);
    assert!(p.abrir(0).is_err() && temporarios(&p).is_empty());
    let mut d = p.abrir_confirmado(0, &preparo).unwrap();
    // Depois de extraído, o texto é local: numera sozinho.
    assert!(d.em_rede() && d.indexando());
    terminar(&mut d);
    assert_eq!(d.line_count(), (100_000, true));
}

#[test]
fn sem_espaco_nao_comeca() {
    let (_dir, _f, mut p) = na_pasta(amostra!("lzma2.7z"));
    let pasta = p.local.pasta.clone();
    p.local = Local::com_espaco(pasta.clone(), |_| Ok(GB + 3089));
    assert_eq!(p.preparo(0).unwrap().unwrap().falta(), 1);
    let e = recusa(&p, 0);
    assert!(e.contains("espaço") && e.contains("faltam"), "{e}");
    assert!(!pasta.exists());
    p.local = Local::com_espaco(pasta, |_| Ok(GB + 3090));
    assert!(p.abrir(0).is_ok());
}

#[test]
fn para_antes_de_encher_o_disco() {
    let texto = "x".repeat(99) + "\n";
    let texto = texto.repeat(1 << 19);
    let copia = vec![EncoderMethod::COPY.into()];
    let (_dir, _f, mut p) = na_pasta(&solido(&[("a.log", texto.as_bytes())], copia));
    let consultas = AtomicU64::new(0);
    p.local = Local::com_espaco(p.local.pasta.clone(), move |_| {
        // Outro programa ocupa o disco no meio da extração.
        let n = consultas.fetch_add(1, Ordering::Relaxed);
        Ok(if n < 4 { 100 * GB } else { 100 << 20 })
    });
    let mut d = p.abrir(0).unwrap();
    terminar(&mut d);
    assert!(d.dano().unwrap().contains("espaço"), "{:?}", d.dano());
    assert!(d.len() > 0 && d.len() < texto.len() as u64);
    assert_eq!(d.rows(0, 1).unwrap()[0].text.len(), 99);
}

#[test]
fn cancelar_no_meio_apaga_o_temporario() {
    let texto = log(300_000);
    // Lento de propósito: a leitura do pacote trava até o teste deixar.
    let f = gravar(&lzma2(&[
        ("a.log", texto.as_bytes()),
        ("b.log", texto.as_bytes()),
    ]));
    let Ok(Conteudo::Lista(mut p)) = abrir(f.path()) else {
        panic!()
    };
    let dir = tempfile::tempdir().unwrap();
    p.local = Local::novo(dir.path().into());
    for i in [0, 1] {
        let segura = Arc::new(Presa::nova(p.acessos.tela.clone(), 100_000));
        p.acessos.tela = segura.clone();
        p.acessos.esquecer_arquivo();
        let d = p.abrir(i).unwrap();
        assert!(d.falta_texto());
        assert_eq!(temporarios(&p).len(), 1);
        let a = d.passagem().unwrap();
        assert!(!a.terminou); // pode já ter parado na `Presa`
        let extracao = a.extracao.unwrap();
        assert_eq!(extracao.tamanho, texto.len() as u64);
        // O segundo depende do primeiro, que está no mesmo bloco.
        assert_eq!(extracao.anteriores > 0, i == 1);
        let t = Instant::now();
        drop(d);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        assert!(temporarios(&p).is_empty());
        p.acessos.tela = segura.fonte.clone();
    }
}

/// Depois de `ate`, falha até alguém soltar.
struct Presa {
    fonte: Arc<dyn ByteSource>,
    ate: u64,
    solta: AtomicBool,
}

impl Presa {
    fn nova(fonte: Arc<dyn ByteSource>, ate: u64) -> Self {
        Self {
            fonte,
            ate,
            solta: AtomicBool::new(false),
        }
    }
}

impl ByteSource for Presa {
    fn len(&self) -> io::Result<u64> {
        self.fonte.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset < self.ate || self.solta.load(Ordering::Relaxed) {
            return self.fonte.read_at(offset, buf);
        }
        std::thread::sleep(Duration::from_millis(1));
        Err(io::Error::from(io::ErrorKind::TimedOut))
    }
}

/// Depois de `ate`, espera até alguém soltar.
struct Parada(Presa);

impl ByteSource for Parada {
    fn len(&self) -> io::Result<u64> {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        while offset >= self.0.ate && !self.0.solta.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.0.fonte.read_at(offset, buf)
    }
}

/// Dois pacotes na mesma fila. A extração do primeiro para no meio.
fn dois_na_fila() -> (tempfile::TempDir, [Pacote; 2], Arc<Parada>, String) {
    let texto = log(300_000);
    let bytes = lzma2(&[("a.log", texto.as_bytes())]);
    let (dir, _f, mut a) = na_pasta(&bytes);
    let (_, _g, mut b) = na_pasta(&bytes);
    b.local = a.local.clone();
    let parada = Arc::new(Parada(Presa::nova(a.acessos.tela.clone(), 100_000)));
    a.acessos.tela = parada.clone();
    a.acessos.esquecer_arquivo();
    (dir, [a, b], parada, texto)
}

fn na_fila(d: &Document) -> bool {
    d.passagem()
        .and_then(|p| p.extracao)
        .is_some_and(|e| e.na_fila)
}

#[test]
fn uma_extracao_espera_a_outra() {
    let (_dir, [a, b], parada, texto) = dois_na_fila();
    let mut primeira = a.abrir(0).unwrap();
    assert!(!na_fila(&primeira));
    let t = Instant::now();
    let cancelada = b.abrir(0).unwrap();
    let mut segunda = b.abrir(0).unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    esperar("entrar na fila", || {
        na_fila(&cancelada) && na_fila(&segunda)
    });
    drop(cancelada);
    std::thread::sleep(Duration::from_millis(100));
    segunda.acompanhar().unwrap();
    assert!(na_fila(&segunda) && segunda.len() == 0);
    parada.0.solta.store(true, Ordering::Relaxed);
    for d in [&mut primeira, &mut segunda] {
        terminar(d);
        assert!(!na_fila(d));
        assert_eq!((d.len(), d.dano()), (texto.len() as u64, None));
    }
    assert_eq!(segunda.line_count(), (300_000, true));
}

#[test]
fn quem_caiu_deixa_outra_extracao_passar() {
    let (_dir, [mut a, b], parada, _) = dois_na_fila();
    // Agora falha, em vez de esperar.
    let presa = Arc::new(Presa::nova(parada.0.fonte.clone(), 100_000));
    a.acessos.tela = presa.clone();
    let mut primeira = a.abrir(0).unwrap();
    esperar("cair", || primeira.index_error().is_some());
    let mut segunda = b.abrir(0).unwrap();
    terminar(&mut segunda);
    presa.solta.store(true, Ordering::Relaxed);
    primeira.resume_indexing();
    terminar(&mut primeira);
    assert_eq!((primeira.dano(), primeira.line_count().0), (None, 300_000));
}

#[test]
fn confere_o_espaco_quando_a_vez_chega() {
    let (_dir, [a, mut b], parada, _) = dois_na_fila();
    let cheio = Arc::new(AtomicBool::new(false));
    let fila = b.local.fila.clone();
    let livre = cheio.clone();
    b.local = Local::com_espaco(b.local.pasta.clone(), move |_| {
        Ok(if livre.load(Ordering::Relaxed) {
            GB
        } else {
            9 * GB
        })
    });
    b.local.fila = fila;
    let _primeira = a.abrir(0).unwrap();
    let mut segunda = b.abrir(0).unwrap();
    cheio.store(true, Ordering::Relaxed);
    parada.0.solta.store(true, Ordering::Relaxed);
    terminar(&mut segunda);
    assert!(
        segunda.dano().unwrap().contains("espaço"),
        "{:?}",
        segunda.dano()
    );
    assert_eq!(segunda.len(), 0);
}

#[test]
fn confere_o_espaco_mesmo_se_a_outra_acabou_antes_da_fila() {
    let (_dir, _f, mut p) = na_pasta(&lzma2(&[("a.log", log(1000).as_bytes())]));
    let consultas = AtomicUsize::new(0);
    // Havia espaço ao abrir, e a outra extração o ocupou antes de esta começar.
    p.local = Local::com_espaco(p.local.pasta.clone(), move |_| {
        let primeira = consultas.fetch_add(1, Ordering::Relaxed) == 0;
        Ok(if primeira { 9 * GB } else { GB })
    });
    let mut d = p.abrir(0).unwrap();
    terminar(&mut d);
    assert!(d.dano().is_some_and(|m| m.contains("espaço")));
    assert_eq!(d.len(), 0);
}

#[test]
fn queda_da_conexao_para_e_continua() {
    let texto = log(300_000);
    let (_dir, _f, mut p) = na_pasta(&lzma2(&[("a.log", texto.as_bytes())]));
    let presa = Arc::new(Presa::nova(p.acessos.tela.clone(), 100_000));
    p.acessos.tela = presa.clone();
    p.acessos.esquecer_arquivo();
    let mut d = p.abrir(0).unwrap();
    esperar("cair", || d.index_error().is_some());
    let a = d.passagem().unwrap();
    assert!(!a.terminou && !a.andando && a.dano.is_none());
    presa.solta.store(true, Ordering::Relaxed);
    d.resume_indexing();
    terminar(&mut d);
    assert_eq!(d.line_count(), (300_000, true));
    assert_eq!((d.dano(), d.index_error()), (None, None));
}

#[test]
fn nome_malicioso_nao_vira_caminho() {
    let nomes = [
        "../../../fora.log",
        "C:/Windows/fora.log",
        "\\\\servidor\\pasta\\fora.log",
        "rustnotes.tmp:fluxo",
    ];
    let entradas = nomes.map(|n| (n, &b"texto\n"[..]));
    let (dir, _f, p) = na_pasta(&lzma2(&entradas));
    for (i, nome) in nomes.iter().enumerate() {
        assert_eq!(p.entradas()[i].nome, *nome);
        let mut d = p.abrir(i).unwrap();
        assert_eq!(tudo(&mut d), ["texto"]);
        let t = temporarios(&p);
        assert!(t.len() == 1 && t[0].starts_with("rustnotes-") && !t[0].contains("fora"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

#[test]
fn pacote_dentro_de_pacote_e_recusado() {
    let dentro = comprimir(b"texto");
    let (_dir, _f, mut p) = na_pasta(&lzma2(&[("a.gz", &dentro)]));
    p.local.espera = Duration::from_secs(20); // só se reconhece o que já saiu
    assert!(recusa(&p, 0).contains("outro pacote"));
    assert!(temporarios(&p).is_empty());
}

#[test]
fn lista_estragada_nao_derruba_o_programa() {
    let inteiro = amostra!("solido.7z");
    let lista = 32 + u64::from_le_bytes(inteiro[12..20].try_into().unwrap()) as usize;
    for i in lista..inteiro.len() {
        for x in [0x00, 0x01, 0x7F, 0xFF] {
            let mut z = inteiro.to_vec();
            z[i] ^= x;
            // Com as somas certas, o conteúdo ruim chega a ser interpretado.
            let soma = crc32fast::hash(&z[lista..]);
            z[28..32].copy_from_slice(&soma.to_le_bytes());
            let soma = crc32fast::hash(&z[12..32]);
            z[8..12].copy_from_slice(&soma.to_le_bytes());
            let fonte: Arc<dyn ByteSource> = Arc::new(MemSource(z));
            let Ok((entradas, s)) = sete::listar(&fonte, Path::new("a.7z")) else {
                continue;
            };
            for (i, entrada) in entradas.iter().enumerate() {
                let mut saiu = 0;
                let _ = s.extrair(i, fonte.clone(), 1 << 20, &mut |p| {
                    if let Parte::Texto(t) = p {
                        saiu += t.len() as u64;
                    }
                    Ok(())
                });
                assert!(saiu <= entrada.tamanho.unwrap_or(0));
            }
        }
    }
}
