use std::io::{Cursor, Write};

use proptest::prelude::*;

use super::*;
use crate::consulta::{Consulta, Padrao};
use crate::criterio::{Campos, Criterios, Registro};
use crate::document::Document;
use crate::logs_de_teste::{Fabricado, codificacao, codificar, em_ordem, inicio, linha};
use crate::pacote::fluxo::testes::comprimir;
use crate::pacote::{Conteudo, abrir_como};
use crate::source::MemSource;

const ENCS: [TextEncoding; 4] = [
    TextEncoding::Utf8,
    TextEncoding::Windows1252,
    TextEncoding::Utf16Le,
    TextEncoding::Utf16Be,
];

fn bom(enc: TextEncoding) -> &'static [u8] {
    match enc {
        TextEncoding::Utf8 => b"\xEF\xBB\xBF",
        TextEncoding::Utf16Le => b"\xFF\xFE",
        TextEncoding::Utf16Be => b"\xFE\xFF",
        TextEncoding::Windows1252 => b"",
    }
}

fn termo(t: &str, enc: TextEncoding) -> Arc<Padrao> {
    let c = Consulta {
        texto: t.into(),
        ..Default::default()
    };
    Arc::new(Padrao::novo(&c, enc).unwrap())
}

fn extrair_em(d: &Document, destino: &Path, ao_vivo: bool) -> Result<Extrato, String> {
    d.extrair(Destino::novo(destino)?, ao_vivo)
}

fn esperar<T>(o_que: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(r) = f() {
            return r;
        }
        assert!(t.elapsed() < Duration::from_secs(90), "demorou: {o_que}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn nomes(pasta: &Path) -> Vec<String> {
    let nome = |e: io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
    let mut nomes: Vec<_> = std::fs::read_dir(pasta).unwrap().map(nome).collect();
    nomes.sort();
    nomes
}

/// O que se pede, conferido aqui de outro jeito: com textos, linha por linha.
#[derive(Clone, Debug, Default)]
struct Quer {
    texto: &'static str,
    thread: &'static str,
    /// Milissegundos desde `inicio`.
    de: Option<i64>,
    ate: Option<i64>,
}

impl Quer {
    fn criterios(&self, enc: TextEncoding) -> Criterios {
        let campos = Campos::ler("", self.thread, "").unwrap();
        let registro = Registro {
            formato: crate::cabecalho::Formato::Iso,
            de: self.de.map(|t| inicio() + t),
            ate: self.ate.map(|t| inicio() + t),
            campos,
        };
        let sem_registro = !registro.tem_periodo() && self.thread.is_empty();
        let textos = [self.texto].into_iter().filter(|t| !t.is_empty());
        Criterios {
            textos: textos.map(|t| termo(t, enc)).collect(),
            registro: (!sem_registro).then(|| Arc::new(registro)),
        }
    }

    fn linhas(&self, log: &str) -> String {
        let hora = |t: Option<i64>| t.map(|t| linha(inicio() + t, 0, "")[..23].to_owned());
        let (de, ate) = (hora(self.de), hora(self.ate));
        let sem_registro = de.is_none() && ate.is_none() && self.thread.is_empty();
        let mut serve = sem_registro;
        let mut saida = String::new();
        for l in log.split_inclusive('\n') {
            if l.starts_with("2026-") && l.contains("-0300 ") {
                let quando = &l[..23];
                let thread = l.split(' ').nth(2).unwrap();
                serve = de.as_ref().is_none_or(|t| quando >= t.as_str())
                    && ate.as_ref().is_none_or(|t| quando <= t.as_str())
                    && (self.thread.is_empty() || self.thread == thread);
            }
            if serve && l.to_lowercase().contains(self.texto) {
                saida += l;
            }
        }
        saida
    }
}

/// Espera o resultado e devolve o que foi gravado.
fn terminar(e: &Extrato) -> Option<(Vec<u8>, Resumo)> {
    match esperar("extração", || e.resultado()) {
        Extraido::Pronto { caminho, resumo } => {
            let bytes = std::fs::read(caminho).unwrap();
            assert_eq!(bytes.len() as u64, resumo.bytes);
            Some((bytes, resumo))
        }
        Extraido::Vazio => None,
        r => panic!("{r:?}"),
    }
}

fn com_bom(enc: TextEncoding, texto: &str) -> Vec<u8> {
    [bom(enc), &codificar(texto, enc)].concat()
}

fn conferir(d: &Document, enc: TextEncoding, tem_bom: bool, quer: &Quer, log: &str) -> Resumo {
    let dir = tempfile::tempdir().unwrap();
    let e = extrair_em(d, &dir.path().join("novo.log"), false).unwrap();
    let esperado = quer.linhas(log);
    let Some((bytes, resumo)) = terminar(&e) else {
        assert!(esperado.is_empty(), "não gravou {} bytes", esperado.len());
        assert!(nomes(dir.path()).is_empty());
        return Resumo::default();
    };
    assert_eq!(nomes(dir.path()), ["novo.log"]);
    let mut certo = codificar(&esperado, enc);
    if tem_bom {
        certo.splice(0..0, bom(enc).iter().copied());
    }
    assert_eq!(resumo.linhas, esperado.split_inclusive('\n').count() as u64);
    assert!(
        bytes == certo,
        "{quer:?}: {} e {}",
        bytes.len(),
        certo.len()
    );
    resumo
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn grava_as_linhas_da_origem_byte_a_byte(
        log in em_ordem(60, 5000),
        enc in codificacao(),
        tem_bom in any::<bool>(),
        texto in prop::sample::select(vec!["", "a", "ação", "conn"]),
        thread in prop::sample::select(vec!["", "2002"]),
        de in prop::option::of(0i64..200_000),
        ate in prop::option::of(0i64..400_000),
        espera in any::<bool>(),
        fim_sem_quebra in any::<bool>(),
    ) {
        let log = if fim_sem_quebra { log.trim_end().to_owned() } else { log };
        let bytes = if tem_bom { com_bom(enc, &log) } else { codificar(&log, enc) };
        let d = Document::from_source(Arc::new(MemSource(bytes)), Some(enc)).unwrap();
        let quer = Quer { texto, thread, de, ate };
        prop_assume!(!quer.criterios(enc).vazios());
        d.filtrar(quer.criterios(enc));
        if espera {
            esperar("filtro", || d.filter_status().unwrap().terminou.then_some(()));
        }
        // Sem o BOM, a codificação escolhida continua valendo.
        let tem_bom = tem_bom && !bom(enc).is_empty();
        conferir(&d, enc, tem_bom, &quer, &log);
    }
}

/// 8 MB em ordem, com continuações e uma linha maior que um passo.
fn log_grande() -> String {
    let mut s = String::new();
    for i in 0..20_000u32 {
        s += &linha(
            inicio() + i64::from(i) * 100,
            i,
            "ação de exemplo, sem nada de real",
        );
        s += if i % 3 == 0 { "\r\n" } else { "\n" };
        if i % 7 == 0 {
            s += "  em exemplo/pilha.p, linha 12\n\n";
        }
        if i == 10_002 {
            s += &"z".repeat(5 << 20);
            s += "\n";
        }
    }
    s
}

fn gravar(dir: &Path, nome: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(nome);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn tar(texto: &[u8]) -> Vec<u8> {
    let mut t = ::tar::Builder::new(Vec::new());
    for (nome, dados) in [("antes.log", &b"nada\n"[..]), ("a.log", texto)] {
        let mut h = ::tar::Header::new_gnu();
        h.set_size(dados.len() as u64);
        t.append_data(&mut h, nome, dados).unwrap();
    }
    t.into_inner().unwrap()
}

fn zip(texto: &[u8]) -> Vec<u8> {
    let mut z = ::zip::write::ZipWriter::new(Cursor::new(Vec::new()));
    let o = ::zip::write::SimpleFileOptions::default();
    z.start_file("a.log", o).unwrap();
    z.write_all(texto).unwrap();
    z.finish().unwrap().into_inner()
}

fn sete(texto: &[u8]) -> Vec<u8> {
    let mut w = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let e = sevenz_rust2::ArchiveEntry::new_file("a.log");
    w.push_archive_entry(e, Some(texto)).unwrap();
    w.finish().unwrap().into_inner()
}

fn abrir(caminho: &Path, rede: bool) -> Document {
    match abrir_como(caminho, rede).unwrap() {
        Conteudo::Texto(d) => *d,
        Conteudo::Lista(p) => {
            p.continuar_lista();
            let i = esperar("lista", || {
                p.entradas().iter().position(|e| e.nome == "a.log")
            });
            match p.preparo(i).unwrap() {
                Some(preparo) => p.abrir_confirmado(i, &preparo).unwrap(),
                None => p.abrir(i).unwrap(),
            }
        }
    }
}

#[test]
fn todos_os_formatos_e_codificacoes() {
    let log = log_grande();
    let quer = Quer {
        thread: "2002",
        de: Some(500_000),
        ate: Some(1_500_000),
        ..Default::default()
    };
    let so_texto = Quer {
        texto: "pilha",
        ..Default::default()
    };
    for enc in ENCS {
        // Sem BOM, o Windows-1252 é reconhecido pelos acentos.
        let origem = com_bom(enc, &log);
        let tem_bom = !bom(enc).is_empty();
        let dir = tempfile::tempdir().unwrap();
        for (nome, bytes) in [
            ("a.log", origem.clone()),
            ("a.log.gz", comprimir(&origem)),
            ("a.zip", zip(&origem)),
            ("a.tar", tar(&origem)),
            ("a.tar.gz", comprimir(&tar(&origem))),
            ("a.7z", sete(&origem)),
        ] {
            let caminho = gravar(dir.path(), nome, &bytes);
            for rede in [false, true] {
                if rede && enc != TextEncoding::Utf8 {
                    continue; // a rede não muda como o texto é lido
                }
                let d = abrir(&caminho, rede);
                assert_eq!(d.encoding(), enc, "{nome}");
                // Logo depois de abrir, com o texto e o filtro ainda pela metade.
                d.filtrar(quer.criterios(enc));
                let r = conferir(&d, enc, tem_bom, &quer, &log);
                assert_eq!((r.dano, r.ultima_de_fora), (None, false));
                d.filtrar(so_texto.criterios(enc));
                conferir(&d, enc, tem_bom, &so_texto, &log);
            }
            assert!(std::fs::read(&caminho).unwrap() == bytes, "{nome} mudou");
        }
    }
}

fn thread(thread: &'static str) -> Criterios {
    let quer = Quer {
        thread,
        ..Default::default()
    };
    quer.criterios(TextEncoding::Utf8)
}

/// Uma fonte que só anda quando o teste deixa.
struct Porteira {
    dados: MemSource,
    ate: AtomicU64,
    esperando: AtomicBool,
}

impl ByteSource for Porteira {
    fn len(&self) -> io::Result<u64> {
        self.dados.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let t = Instant::now();
        while offset + buf.len() as u64 > self.ate.load(Ordering::Relaxed) {
            self.esperando.store(true, Ordering::Relaxed);
            if t.elapsed() > Duration::from_secs(30) {
                return Err(io::Error::other("ninguém abriu a porteira"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.dados.read_at(offset, buf)
    }
}

fn com_porteira() -> (Arc<Porteira>, Document) {
    let dados = log_grande().into_bytes();
    let p = Arc::new(Porteira {
        dados: MemSource(dados),
        ate: AtomicU64::new(6 << 20),
        esperando: AtomicBool::new(false),
    });
    let d = Document::da_rede(p.clone(), p.clone(), None).unwrap();
    d.filtrar(thread("2002"));
    (p, d)
}

#[test]
fn cancelar_no_meio_apaga_o_parcial() {
    let dir = tempfile::tempdir().unwrap();
    let destino = gravar(dir.path(), "velho.log", b"antigo");
    let (p, d) = com_porteira();
    let e = extrair_em(&d, &destino, false).unwrap();
    esperar("parcial", || {
        (nomes(dir.path()).len() == 2 && p.esperando.load(Ordering::Relaxed)).then_some(())
    });
    assert!(e.resultado().is_none() && e.progresso() < 1.0);
    e.cancelar();
    p.ate.store(u64::MAX, Ordering::Relaxed);
    let r = esperar("cancelar", || e.resultado());
    assert_eq!(r, Extraido::Cancelado);
    assert_eq!(nomes(dir.path()), ["velho.log"]);
    assert_eq!(std::fs::read(&destino).unwrap(), b"antigo");

    // Descartar também.
    let (p, d) = com_porteira();
    let e = extrair_em(&d, &destino, false).unwrap();
    p.ate.store(u64::MAX, Ordering::Relaxed);
    drop(e);
    assert_eq!(nomes(dir.path()), ["velho.log"]);
}

#[test]
fn continua_sem_o_documento() {
    let dir = tempfile::tempdir().unwrap();
    let destino = dir.path().join("novo.log");
    let (p, d) = com_porteira();
    let e = extrair_em(&d, &destino, false).unwrap();
    p.ate.store(u64::MAX, Ordering::Relaxed);
    drop(d);
    let (bytes, _) = terminar(&e).unwrap();
    let quer = Quer {
        thread: "2002",
        ..Default::default()
    };
    assert!(bytes == quer.linhas(&log_grande()).into_bytes());
}

#[test]
fn disco_cheio_apaga_o_parcial_e_avisa() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = gravar(dir.path(), "velho.log", b"antigo");
    // 40 MB, e todas as linhas passam.
    let f = Fabricado::novo(400_000, em_ordem_grande);
    let d = Document::from_source(f, None).unwrap();
    d.set_filter(Some(termo("n", TextEncoding::Utf8)));
    for cabe in [0, 1] {
        // O disco aceita criar o arquivo e depois enche.
        let vezes = AtomicU64::new(0);
        let livre = move |_: &Path| {
            let ja_encheu = vezes.fetch_add(1, Ordering::Relaxed) >= cabe;
            Ok(if ja_encheu { 1000 } else { u64::MAX })
        };
        let destino = Destino::novo(&final_).unwrap();
        let e = d.extrair_para(destino, false, Arc::new(livre)).unwrap();
        let r = esperar("disco cheio", || e.resultado());
        assert!(
            matches!(&r, Extraido::Erro(e) if e.contains("espaço")),
            "{r:?}"
        );
        assert_eq!(nomes(dir.path()), ["velho.log"]);
        assert_eq!(std::fs::read(&final_).unwrap(), b"antigo");
    }
}

#[test]
fn um_nome_que_surge_no_meio_pede_outro() {
    let dir = tempfile::tempdir().unwrap();
    let final_ = dir.path().join("novo.log");
    let (p, d) = com_porteira();
    let e = extrair_em(&d, &final_, false).unwrap();
    gravar(dir.path(), "novo.log", b"de outro programa");
    p.ate.store(u64::MAX, Ordering::Relaxed);
    let r = esperar("sem nome", || e.resultado());
    assert!(matches!(r, Extraido::SemNome { .. }), "{r:?}");
    // Um nome ruim pode ser trocado de novo.
    assert!(matches!(e.usar_nome(dir.path()), Extraido::SemNome { .. }));
    let outro = dir.path().join("outro.log");
    let r = e.usar_nome(&outro);
    assert!(
        matches!(&r, Extraido::Pronto { caminho, .. } if *caminho == outro),
        "{r:?}"
    );
    assert_eq!(nomes(dir.path()), ["novo.log", "outro.log"]);
    assert_eq!(std::fs::read(&final_).unwrap(), b"de outro programa");
    let quer = Quer {
        thread: "2002",
        ..Default::default()
    };
    assert!(std::fs::read(&outro).unwrap() == quer.linhas(&log_grande()).into_bytes());
}

#[test]
fn a_origem_nunca_e_o_destino() {
    let dir = tempfile::tempdir().unwrap();
    let log = linha(inicio(), 2, "oi") + "\n";
    let origem = gravar(dir.path(), "a.log", log.as_bytes());
    let gz = gravar(dir.path(), "b.gz", &comprimir(log.as_bytes()));
    let outra = gravar(dir.path(), "c.log", b"outra aba\n");
    let _outra = Document::open(&outra).unwrap();
    for (i, caminho) in [&origem, &gz].into_iter().enumerate() {
        let d = abrir(caminho, false);
        d.filtrar(thread("2002"));
        let ligado = dir.path().join(format!("ligado{i}.log"));
        std::fs::hard_link(caminho, &ligado).unwrap();
        for destino in [caminho, &ligado, &outra] {
            assert!(
                extrair_em(&d, destino, false).is_err(),
                "{}",
                destino.display()
            );
        }
    }
    assert_eq!(std::fs::read(&origem).unwrap(), log.as_bytes());
    assert_eq!(nomes(dir.path()).len(), 5);
}

#[test]
fn origem_truncada_ou_reescrita_nao_deixa_resultado() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_grande().into_bytes();
    let outro = [b"outro comeco\n", &log[..]].concat();
    for novo in [&log[..5 << 20], &outro] {
        let origem = gravar(dir.path(), "a.log", &log);
        let d = Document::open(&origem).unwrap();
        d.filtrar(thread("2002"));
        std::fs::write(&origem, novo).unwrap();
        let e = extrair_em(&d, &dir.path().join("novo.log"), false).unwrap();
        let r = esperar("erro", || e.resultado());
        assert!(matches!(r, Extraido::Erro(_)), "{r:?}");
        assert_eq!(nomes(dir.path()), ["a.log"]);
    }
}

#[test]
fn origem_trocada_por_outro_arquivo_termina_com_o_original() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_grande();
    let origem = gravar(dir.path(), "a.log", log.as_bytes());
    let d = Document::open(&origem).unwrap();
    d.filtrar(thread("2002"));
    std::fs::rename(&origem, dir.path().join("a.1.log")).unwrap();
    std::fs::write(&origem, "outro arquivo\n").unwrap();
    let quer = Quer {
        thread: "2002",
        ..Default::default()
    };
    conferir(&d, TextEncoding::Utf8, false, &quer, &log);
}

#[test]
fn ao_vivo_a_linha_pela_metade_fica_de_fora() {
    let dir = tempfile::tempdir().unwrap();
    let uma = linha(inicio(), 2, "um") + "\n";
    let metade = linha(inicio() + 5, 2, "dois, pela met");
    let origem = gravar(dir.path(), "a.log", (uma.clone() + &metade).as_bytes());
    let mut d = Document::open(&origem).unwrap();
    d.filtrar(thread("2002"));
    let novo = dir.path().join("novo.log");
    let extrair =
        |d: &Document, ao_vivo| terminar(&extrair_em(d, &novo, ao_vivo).unwrap()).unwrap();
    // Um arquivo parado termina assim mesmo.
    let (bytes, resumo) = extrair(&d, false);
    assert_eq!(bytes, (uma.clone() + &metade).as_bytes());
    assert_eq!((resumo.linhas, resumo.ultima_de_fora), (2, false));
    let (bytes, resumo) = extrair(&d, true);
    assert_eq!(bytes, uma.as_bytes());
    assert_eq!((resumo.linhas, resumo.ultima_de_fora), (1, true));
    // Mesmo sem o modo ao vivo, dá para ver que o arquivo cresceu depois do clique.
    let mais = "ade\n".to_owned() + &linha(inicio() + 9, 2, "três") + "\n";
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&origem)
        .unwrap();
    f.write_all(mais.as_bytes()).unwrap();
    let (bytes, resumo) = extrair(&d, false);
    assert_eq!(
        (bytes.as_slice(), resumo.ultima_de_fora),
        (uma.as_bytes(), true)
    );
    d.acompanhar().unwrap();
    assert_eq!(extrair(&d, true).0, (uma + &metade + &mais).as_bytes());
}

/// Um milhão de linhas, 100 MB: uma a cada 10 ms.
fn em_ordem_grande(i: u64) -> Option<i64> {
    (!i.is_multiple_of(5)).then_some(i as i64 * 10)
}

/// Há um pedaço antigo que nenhum dos lugares olhados mostra.
fn com_pedaco_perdido(i: u64) -> Option<i64> {
    let perdida = (800_010..800_020).contains(&i);
    let t = if perdida { i - 200_000 } else { i };
    Some(t as i64 * 10)
}

fn do_meio(d: &Document) {
    let quer = Quer {
        de: Some(5_000_000),
        ate: Some(7_000_050),
        ..Default::default()
    };
    d.filtrar(quer.criterios(TextEncoding::Utf8));
}

#[test]
fn um_periodo_so_le_o_trecho_dele() {
    let f = Fabricado::novo(1_000_000, em_ordem_grande);
    let d = Document::da_rede(f.clone(), f.clone(), None).unwrap();
    do_meio(&d);
    let dir = tempfile::tempdir().unwrap();
    // Com o filtro da tela ainda procurando, e depois de terminado.
    for _ in 0..2 {
        let antes = f.ler_lidos();
        let e = extrair_em(&d, &dir.path().join("novo.log"), false).unwrap();
        let (_, resumo) = terminar(&e).unwrap();
        // De 500.001 a 700.005: a 500.000 é a continuação de uma linha de antes.
        assert_eq!(resumo.linhas, 200_005);
        assert!(resumo.so_o_periodo);
        esperar("filtro", || {
            d.filter_status().unwrap().terminou.then_some(())
        });
        let lidos = f.ler_lidos() - antes;
        assert!(lidos < 50 << 20, "leu {lidos}");
    }
    assert!(d.leria_da_rede().unwrap() < 21 << 20);
}

#[test]
fn desordem_no_caminho_faz_ler_tudo() {
    // O pedaço perdido está dentro do trecho do período, e prova que pode haver outros fora.
    let f = Fabricado::novo(1_000_000, |i| {
        let t = if i == 600_000 { 100 } else { i };
        Some(if i == 900_001 {
            5_500_000
        } else {
            t as i64 * 10
        })
    });
    let d = Document::da_rede(f.clone(), f.clone(), None).unwrap();
    do_meio(&d);
    let dir = tempfile::tempdir().unwrap();
    let e = extrair_em(&d, &dir.path().join("novo.log"), false).unwrap();
    let (bytes, resumo) = terminar(&e).unwrap();
    assert!(!resumo.so_o_periodo);
    let texto = String::from_utf8(bytes).unwrap();
    assert!(texto.contains(" n900001 "), "a linha de fora do trecho");
    assert_eq!(resumo.linhas, 200_006);
    assert_eq!(texto.lines().count() as u64, resumo.linhas);

    // Nada mostra este, e por isso o aviso continua.
    let f = Fabricado::novo(1_000_000, com_pedaco_perdido);
    let d = Document::da_rede(f.clone(), f, None).unwrap();
    do_meio(&d);
    let e = extrair_em(&d, &dir.path().join("outro.log"), false).unwrap();
    assert!(terminar(&e).unwrap().1.so_o_periodo);
}

#[test]
fn blocos_sem_resultado_nao_sao_lidos() {
    let f = Fabricado::novo(1_000_000, em_ordem_grande);
    let d = Document::da_rede(f.clone(), f.clone(), None).unwrap();
    d.set_filter(Some(termo("n99999 ", TextEncoding::Utf8)));
    esperar("filtro", || {
        d.filter_status().unwrap().terminou.then_some(())
    });
    let antes = f.ler_lidos();
    let dir = tempfile::tempdir().unwrap();
    let e = extrair_em(&d, &dir.path().join("novo.log"), false).unwrap();
    assert_eq!(terminar(&e).unwrap().1.linhas, 1);
    assert!(f.ler_lidos() - antes < 1 << 20);
    assert!(d.leria_da_rede().unwrap() <= 128 << 10);
}

#[test]
fn pacote_danificado_avisa_que_falta_texto() {
    let dir = tempfile::tempdir().unwrap();
    let gz = comprimir(log_grande().as_bytes());
    let caminho = gravar(dir.path(), "a.gz", &gz[..gz.len() / 2]);
    let d = abrir(&caminho, false);
    d.filtrar(thread("2002"));
    let e = extrair_em(&d, &dir.path().join("novo.log"), false).unwrap();
    let (_, resumo) = terminar(&e).unwrap();
    assert!(resumo.dano.is_some() && resumo.linhas > 0);
}

#[test]
fn sem_filtro_nao_ha_o_que_extrair() {
    let dir = tempfile::tempdir().unwrap();
    let d = Document::from_source(Arc::new(MemSource(b"a\n".to_vec())), None).unwrap();
    assert!(extrair_em(&d, &dir.path().join("a.log"), false).is_err());
    assert!(nomes(dir.path()).is_empty());
}

/// Executado de novo por `encerrar_a_forca`, em outro processo, que não termina sozinho.
#[test]
fn processo_que_vai_ser_encerrado() {
    let Some(pasta) = std::env::var_os("RUSTNOTES_TESTE_ENCERRAR") else {
        return;
    };
    let pasta = PathBuf::from(pasta);
    let (_p, d) = com_porteira();
    let _e = extrair_em(&d, &pasta.join("velho.log"), false).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn encerrar_a_forca_nao_toca_no_destino() {
    let dir = tempfile::tempdir().unwrap();
    let destino = gravar(dir.path(), "velho.log", b"antigo");
    let mut filho = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "extrair::testes::processo_que_vai_ser_encerrado"])
        .env("RUSTNOTES_TESTE_ENCERRAR", dir.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    esperar("parcial", || (nomes(dir.path()).len() == 2).then_some(()));
    std::thread::sleep(Duration::from_millis(200));
    filho.kill().unwrap();
    filho.wait().unwrap();
    assert_eq!(std::fs::read(&destino).unwrap(), b"antigo");
    // A sobra tem um nome que diz o que ela é, e não atrapalha a próxima vez.
    let sobra = nomes(dir.path());
    assert!(
        sobra
            .iter()
            .any(|n| n.starts_with("velho.log.rustnotes-parcial-"))
    );
    let (p, d) = com_porteira();
    p.ate.store(u64::MAX, Ordering::Relaxed);
    assert!(terminar(&extrair_em(&d, &destino, false).unwrap()).is_some());
    assert_ne!(std::fs::read(&destino).unwrap(), b"antigo");
}
