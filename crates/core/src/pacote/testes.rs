use std::io::{Cursor, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ::zip::CompressionMethod::{Deflated, Stored};
use ::zip::write::{SimpleFileOptions, ZipWriter};

use super::*;
use crate::consulta::{Consulta, Padrao};
use crate::document::{LineLookup, Mudanca};
use crate::encoding::TextEncoding;
use crate::source::{ByteSource, FileSource};
use crate::tarefas::{Salto, Sentido};
use fluxo::testes::comprimir;

fn gravar(bytes: &[u8]) -> tempfile::NamedTempFile {
    let mut f = tempfile::NamedTempFile::new().unwrap();
    f.write_all(bytes).unwrap();
    f
}

fn criar_zip(entradas: &[(&str, &[u8], ::zip::CompressionMethod)]) -> Vec<u8> {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    for (nome, dados, metodo) in entradas {
        let o = SimpleFileOptions::default().compression_method(*metodo);
        z.start_file(*nome, o).unwrap();
        z.write_all(dados).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn abrir_bytes(bytes: &[u8]) -> (tempfile::NamedTempFile, io::Result<Conteudo>) {
    let f = gravar(bytes);
    // Com o computador ocupado, uma lista pequena também pode demorar.
    let c = abrir_esperando(f.path(), false, Duration::from_secs(20));
    (f, c)
}

fn texto_unico(bytes: &[u8]) -> (tempfile::NamedTempFile, Box<Document>) {
    match abrir_bytes(bytes) {
        (f, Ok(Conteudo::Texto(d))) => (f, d),
        (_, Ok(Conteudo::Lista(p))) => panic!("virou lista: {:?}", p.entradas()),
        (_, Err(e)) => panic!("{e}"),
    }
}

fn lista(bytes: &[u8]) -> (tempfile::NamedTempFile, Pacote) {
    match abrir_bytes(bytes) {
        (f, Ok(Conteudo::Lista(p))) => (f, *p),
        (_, Ok(Conteudo::Texto(_))) => panic!("abriu direto"),
        (_, Err(e)) => panic!("{e}"),
    }
}

fn erro(bytes: &[u8]) -> String {
    match abrir_bytes(bytes).1 {
        Ok(_) => panic!("abriu"),
        Err(e) => e.to_string(),
    }
}

fn esperar(o_que: &str, mut cond: impl FnMut() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < Duration::from_secs(20), "demorou: {o_que}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Acompanha a passagem como a janela faz, até o fim.
fn terminar(d: &mut Document) {
    esperar("terminar", || {
        d.acompanhar().unwrap();
        !d.falta_texto() && d.line_count().1
    });
}

fn textos(d: &Document, topo: u64, n: usize) -> Vec<String> {
    let linhas = d.rows(topo, n).unwrap();
    linhas.into_iter().map(|l| l.text).collect()
}

fn tudo(d: &mut Document) -> Vec<String> {
    terminar(d);
    textos(d, 0, 1000)
}

fn log(linhas: usize) -> String {
    (0..linhas)
        .map(|i| {
            let nivel = if i % 1000 == 777 { "ERRO" } else { "INFO" };
            format!("{i} {nivel} tempo={}\n", i * 104_729 % 99_991)
        })
        .collect()
}

fn padrao(t: &str) -> Option<Arc<Padrao>> {
    let c = Consulta {
        texto: t.into(),
        ..Default::default()
    };
    Some(Arc::new(Padrao::novo(&c, TextEncoding::Utf8).unwrap()))
}

fn trocar(bytes: &mut [u8], de: &[u8], para: &[u8]) -> usize {
    assert_eq!(de.len(), para.len());
    let mut n = 0;
    for i in 0..=bytes.len() - de.len() {
        if bytes[i..].starts_with(de) {
            bytes[i..i + de.len()].copy_from_slice(para);
            n += 1;
        }
    }
    n
}

/// Posição do cabeçalho `n` da lista de um zip.
fn central(z: &[u8], n: usize) -> usize {
    let mut achados = (0..z.len()).filter(|i| z[*i..].starts_with(b"PK\x01\x02"));
    achados.nth(n).unwrap()
}

#[test]
fn pacote_equivale_ao_arquivo_comum() {
    let texto = log(200_000);
    let comum = gravar(texto.as_bytes());
    let mut comum = Document::open(comum.path()).unwrap();
    let gz = comprimir(texto.as_bytes());
    for pacote in [
        gz,
        criar_zip(&[("a.log", texto.as_bytes(), Deflated)]),
        criar_zip(&[("a.log", texto.as_bytes(), Stored)]),
    ] {
        let (_f, mut d) = texto_unico(&pacote);
        // O início já está pronto, e o filtro é ligado antes de terminar.
        assert_eq!(textos(&d, 0, 3), textos(&comum, 0, 3));
        assert!(d.em_pacote() && d.parece_texto());
        d.set_filter(padrao("erro"));
        d.set_search(padrao("tempo=9"));
        comum.set_filter(padrao("erro"));
        comum.set_search(padrao("tempo=9"));
        terminar(&mut d);
        terminar(&mut comum);
        let pronto = |d: &Document| {
            let ok = |a: Option<crate::tarefas::Andamento>| a.is_some_and(|a| a.terminou);
            ok(d.filter_status()) && ok(d.search_status())
        };
        esperar("filtro", || pronto(&d) && pronto(&comum));
        assert_eq!(d.len(), comum.len());
        assert_eq!(d.line_count(), comum.line_count());
        assert_eq!(d.filter_status(), comum.filter_status());
        assert_eq!(d.filter_status().unwrap().total, 200);
        assert_eq!(d.search_status(), comum.search_status());
        assert_eq!(
            d.filtered_rows(150, 20).unwrap(),
            comum.filtered_rows(150, 20).unwrap()
        );
        assert_eq!(
            d.find_line(123_456).unwrap(),
            comum.find_line(123_456).unwrap()
        );
        let fim = d.end_top(30).unwrap();
        assert_eq!(d.rows(fim, 30).unwrap(), comum.rows(fim, 30).unwrap());
        assert_eq!(d.passagem().and_then(|p| p.dano), None);
        d.set_encoding(TextEncoding::Windows1252);
        terminar(&mut d);
        assert_eq!(d.line_count(), (200_000, true));
        comum.set_filter(None);
        comum.set_search(None);
    }
}

#[test]
fn busca_espera_o_texto_que_falta() {
    let mut texto = log(300_000);
    texto.push_str("agulha no fim");
    let gz = comprimir(texto.as_bytes());
    let f = gravar(&gz);
    let achar = |de: u64, sentido| {
        // Na rede simulada, nada além do início está pronto.
        let Ok(Conteudo::Texto(mut d)) = abrir_como(f.path(), true) else {
            panic!()
        };
        assert!(d.falta_texto() && !d.indexando());
        d.set_search(padrao("agulha"));
        d.jump(de, sentido);
        assert!(d.jump_pending());
        let mut achado = None;
        esperar("achar", || {
            d.acompanhar().unwrap();
            achado = d.jump_result();
            achado.is_some()
        });
        assert!(!d.jump_pending());
        achado.unwrap()
    };
    let posicao = texto.len() as u64 - 13;
    let achou = |deu_a_volta| Salto::Achou {
        posicao,
        deu_a_volta,
    };
    assert_eq!(achar(0, Sentido::Proxima), achou(false));
    assert_eq!(achar(0, Sentido::Anterior), achou(true));
}

#[test]
fn numeros_de_linha_so_falham_quando_faltam() {
    let gz = comprimir(log(300_000).as_bytes());
    let f = gravar(&gz);
    let Ok(Conteudo::Texto(mut d)) = abrir_como(f.path(), true) else {
        panic!()
    };
    assert_eq!(d.find_line(299_999).unwrap(), LineLookup::NotIndexedYet);
    assert_eq!(d.find_line(900_000).unwrap(), LineLookup::NotIndexedYet);
    assert!(matches!(d.find_line(100).unwrap(), LineLookup::Found(_)));
    assert!(!d.line_count().1);
    d.resume_indexing();
    assert!(d.indexando());
    terminar(&mut d);
    assert!(matches!(
        d.find_line(299_999).unwrap(),
        LineLookup::Found(_)
    ));
    assert_eq!(d.find_line(300_000).unwrap(), LineLookup::OutOfRange);
}

#[test]
fn na_rede_so_le_adiante_quando_alguem_rola() {
    let texto = log(1_500_000);
    let f = gravar(&comprimir(texto.as_bytes()));
    let Ok(Conteudo::Texto(mut d)) = abrir_como(f.path(), true) else {
        panic!()
    };
    let inicio = d.len();
    std::thread::sleep(Duration::from_millis(100));
    d.acompanhar().unwrap();
    assert_eq!(d.len(), inicio);
    assert!(inicio < 1 << 20);
    assert!(d.preparar_adiante(inicio - 100));
    esperar("adiante", || {
        d.acompanhar().unwrap();
        d.len() >= inicio + (4 << 20)
    });
    std::thread::sleep(Duration::from_millis(100));
    d.acompanhar().unwrap();
    assert!(d.falta_texto() && d.len() < inicio + (6 << 20));
    assert!(!d.preparar_adiante(1000));
    d.set_filter(padrao("erro"));
    terminar(&mut d);
    assert_eq!(d.len(), texto.len() as u64);
}

#[test]
fn lista_e_abre_cada_entrada() {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default();
    z.add_directory("logs/", o).unwrap();
    for (nome, texto, o) in [
        ("logs/a.log", "texto a\n", o),
        ("logs/vazio.log", "", o),
        ("logs/ação.log", "grande\n", o.large_file(true)),
    ] {
        z.start_file(nome, o).unwrap();
        z.write_all(texto.as_bytes()).unwrap();
    }
    let z = z.finish().unwrap().into_inner();
    // Com bytes estranhos depois do pacote também funciona.
    for depois in [0, 30] {
        let bytes = [z.clone(), vec![b'x'; depois]].concat();
        let (_f, p) = lista(&bytes);
        let entradas = p.entradas();
        let nomes: Vec<_> = entradas.iter().map(|e| e.nome.as_str()).collect();
        assert_eq!(
            nomes,
            ["logs/", "logs/a.log", "logs/vazio.log", "logs/ação.log"]
        );
        assert_eq!(p.entradas()[0].impedimento, Some(Impedimento::Pasta));
        assert_eq!(p.entradas()[1].tamanho, Some(8));
        assert_eq!(tudo(&mut p.abrir(1).unwrap()), ["texto a"]);
        assert!(tudo(&mut p.abrir(2).unwrap()).is_empty());
        assert_eq!(tudo(&mut p.abrir(3).unwrap()), ["grande"]);
        assert!(p.abrir(0).is_err() && p.abrir(99).is_err());
    }
}

#[test]
fn nomes_maliciosos_ou_repetidos_so_aparecem() {
    let nomes = [
        "../../../Windows/x.log",
        "C:\\Windows\\System32\\y.log",
        "CON",
        "linha\nnova\u{202E}gol.txt",
        "igual1.log",
        "igual2.log",
    ];
    let entradas: Vec<_> = nomes.iter().map(|n| (*n, n.as_bytes(), Deflated)).collect();
    let mut z = criar_zip(&entradas);
    // No cabeçalho e na lista; o conteúdo está compactado e não muda
    assert!(trocar(&mut z, b"igual2.log", b"igual1.log") >= 2);
    let (_f, p) = lista(&z);
    let entradas = p.entradas();
    let vistos: Vec<_> = entradas.iter().map(|e| e.nome.as_str()).collect();
    assert_eq!(vistos[..3], nomes[..3]);
    assert_eq!(vistos[3], "linha·nova·gol.txt");
    assert_eq!(vistos[4..], ["igual1.log", "igual1.log"]);
    assert_eq!(tudo(&mut p.abrir(0).unwrap()), [nomes[0]]);
    assert_eq!(tudo(&mut p.abrir(4).unwrap()), ["igual1.log"]);
    assert_eq!(tudo(&mut p.abrir(5).unwrap()), ["igual2.log"]);
    let longo = "x".repeat(5000) + "/fim.log";
    let curto = nome_para_mostrar(&longo);
    assert!(curto.chars().count() == NOME_MAXIMO && curto.ends_with("/fim.log"));
    // Cem mil nomes assim não podem ocupar mais de cem megabytes.
    let curto = nome_para_mostrar(&("\u{1F4C4}".repeat(5000) + "/fim.log"));
    assert!(curto.len() <= BYTES_DO_NOME && curto.ends_with("/fim.log"));
}

#[test]
fn senha_e_compressao_rara_tem_motivo() {
    let mut z = criar_zip(&[
        ("a", b"aaa", Stored),
        ("b", b"bbb", Stored),
        ("c", b"ccc", Stored),
    ]);
    let (senha, rara) = (central(&z, 0), central(&z, 1));
    z[senha + 8] |= 1;
    z[rara + 10] = 14; // LZMA
    let (_f, p) = lista(&z);
    let motivos: Vec<_> = p.entradas().iter().map(|e| e.impedimento).collect();
    assert_eq!(
        motivos,
        [
            Some(Impedimento::Senha),
            Some(Impedimento::Compressao),
            None
        ]
    );
    assert_eq!(p.abrir(0).err().unwrap().to_string(), "protegido por senha");
    // Com um arquivo só, a lista mostra o motivo.
    let mut z = criar_zip(&[("a", b"aaa", Stored)]);
    let senha = central(&z, 0);
    z[senha + 8] |= 1;
    assert_eq!(lista(&z).1.entradas().len(), 1);
}

#[test]
fn tamanhos_falsos_sao_percebidos() {
    let texto = log(5000);
    let z = criar_zip(&[("a", texto.as_bytes(), Deflated)]);
    let c = central(&z, 0);
    for declarado in [0u32, 10, 0xFFFF_FFF0] {
        let mut z = z.clone();
        z[c + 24..c + 28].copy_from_slice(&declarado.to_le_bytes());
        let (_f, mut d) = texto_unico(&z);
        terminar(&mut d);
        assert_eq!(d.len(), texto.len() as u64);
        assert!(d.passagem().unwrap().dano.is_some(), "{declarado}");
    }
    // O tamanho compactado: menor corta o texto; maior que o arquivo é recusado.
    let mut menor = z.clone();
    menor[c + 20..c + 24].copy_from_slice(&5000u32.to_le_bytes());
    let (_f, mut d) = texto_unico(&menor);
    terminar(&mut d);
    assert!(d.passagem().unwrap().dano.is_some());
    assert!(d.len() < texto.len() as u64);
    let mut maior = z.clone();
    maior[c + 20..c + 24].copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
    assert!(erro(&maior).contains("danificado"));
}

#[test]
fn pacote_danificado_mostra_o_que_deu() {
    let texto = log(100_000);
    let mut gz = comprimir(texto.as_bytes());
    let meio = gz.len() / 2;
    for n in [meio, gz.len() - 3] {
        let (_f, mut d) = texto_unico(&gz[..n]);
        terminar(&mut d);
        let dano = d.passagem().unwrap().dano.unwrap();
        assert!(dano.contains("incompleto"), "{dano}");
        assert_eq!(textos(&d, 0, 1), ["0 INFO tempo=0"]);
        assert!(d.line_count().0 > 10_000);
        // Filtrar um pacote danificado também termina.
        d.set_filter(padrao("erro"));
        esperar("filtro", || d.filter_status().unwrap().terminou);
    }
    for b in &mut gz[meio..meio + 40] {
        *b ^= 0x5A;
    }
    let (_f, mut d) = texto_unico(&gz);
    terminar(&mut d);
    assert!(d.passagem().unwrap().dano.is_some());
    assert_eq!(textos(&d, 0, 1), ["0 INFO tempo=0"]);

    let z = criar_zip(&[("a", texto.as_bytes(), Deflated)]);
    assert!(erro(&z[..z.len() / 2]).contains("no fim"));
    assert!(erro(&gz[..15]).contains("incompleto"));
}

#[test]
fn bomba_nao_ocupa_memoria_nem_prende() {
    // 1 GB de zeros em 1 MB
    let mut g = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
    let zeros = vec![0; 1 << 20];
    for _ in 0..1024 {
        g.write_all(&zeros).unwrap();
    }
    let (_f, d) = texto_unico(&g.finish().unwrap());
    assert!(!d.parece_texto());
    let t = Instant::now();
    drop(d);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
}

#[test]
fn listas_grandes_demais_sao_recusadas_sem_ler() {
    let z = criar_zip(&[("a", b"x", Stored), ("b", b"y", Stored)]);
    // Um registro do Zip64 que promete bilhões de entradas
    let fim = z.len() - 22;
    let mut falso = z[..fim].to_vec();
    let onde = falso.len() as u64;
    let mut r = b"PK\x06\x06".to_vec();
    r.extend(44u64.to_le_bytes());
    r.resize(24, 0);
    for v in [1u64 << 40, 1 << 40, 1 << 45, 0] {
        r.extend(v.to_le_bytes());
    }
    falso.extend(&r);
    falso.extend(b"PK\x06\x07\0\0\0\0");
    falso.extend(onde.to_le_bytes());
    falso.extend([1, 0, 0, 0]);
    falso.extend(&z[fim..]);
    assert!(erro(&falso).contains("arquivos demais"), "{}", erro(&falso));
    // A quantidade mente, mas a lista acaba antes.
    let mut mente = z.clone();
    mente[fim + 10..fim + 12].copy_from_slice(&60_000u16.to_le_bytes());
    assert!(erro(&mente).contains("danificado"));
    let mut partes = z.clone();
    partes[fim + 4] = 2;
    assert!(erro(&partes).contains("várias partes"));
}

#[test]
fn zip64_com_muitas_entradas() {
    let nomes: Vec<String> = (0..70_000).map(|i| format!("{i}.log")).collect();
    let entradas: Vec<_> = nomes.iter().map(|n| (&**n, n.as_bytes(), Stored)).collect();
    let (_f, p) = lista(&criar_zip(&entradas));
    assert_eq!(p.entradas().len(), 70_000);
    assert_eq!(p.entradas()[69_999].nome, "69999.log");
    assert_eq!(tudo(&mut p.abrir(69_999).unwrap()), ["69999.log"]);
}

#[test]
fn reconhece_pelo_conteudo() {
    for texto in [
        "PK é um prefixo de log\n",
        "\u{1F}\u{8B} não é gzip\n",
        "7z\n",
    ] {
        let (_f, mut d) = texto_unico(texto.as_bytes());
        assert!(!d.em_pacote(), "{texto}");
        terminar(&mut d);
        assert_eq!(d.line_count().0, 1);
    }
    assert!(erro(b"7z\xBC\xAF\x27\x1C\0\0").contains("fica no final"));
    assert!(erro(b"Rar!\x1A\x07\0").contains(".rar"));
    let vazio = criar_zip(&[]);
    assert!(erro(&vazio).contains("vazio"));
    // Um pacote dentro de outro
    let dentro = criar_zip(&[("a.gz", &comprimir(b"x"), Stored)]);
    assert!(erro(&dentro).contains("outro pacote"));
    assert!(erro(&comprimir(&comprimir(b"x"))).contains("outro pacote"));
    // Imagens e programas abrem, com aviso.
    let binario: Vec<u8> = (0..50_000u32).map(|i| (i * i % 251) as u8).collect();
    assert!(!texto_unico(&comprimir(&binario)).1.parece_texto());
    let utf16: Vec<u8> = "linha\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(texto_unico(&comprimir(&utf16.repeat(99))).1.parece_texto());
}

#[test]
fn utf16_com_bom_cortado_em_qualquer_lugar() {
    let mut texto = vec![0xFF, 0xFE];
    texto.extend(log(100_000).encode_utf16().flat_map(u16::to_le_bytes));
    let (_f, mut d) = texto_unico(&comprimir(&texto));
    assert_eq!(d.encoding(), TextEncoding::Utf16Le);
    terminar(&mut d);
    assert_eq!(d.line_count(), (100_000, true));
    let LineLookup::Found(p) = d.find_line(99_999).unwrap() else {
        panic!()
    };
    assert!(textos(&d, p, 1)[0].starts_with("99999 "));
}

#[test]
fn percebe_quando_o_pacote_muda_e_nunca_o_altera() {
    let gz = comprimir(log(1000).as_bytes());
    let (mut f, mut d) = texto_unico(&gz);
    terminar(&mut d);
    assert_eq!(d.conferir().unwrap(), Mudanca::Nenhuma);
    assert!(std::fs::read(f.path()).unwrap() == gz);
    f.write_all(b"mais").unwrap();
    assert!(matches!(d.conferir().unwrap(), Mudanca::Cresceu { .. }));
    f.as_file().set_len(5).unwrap();
    assert_eq!(d.conferir().unwrap(), Mudanca::Encolheu);
}

/// Quantos bytes a rede entregaria, somando todos os leitores.
#[test]
fn na_rede_o_pacote_e_baixado_quase_uma_vez_so() {
    /// A passagem espera o teste a cada leitura, como em uma rede mais lenta que a tela e o filtro.
    #[derive(Default)]
    struct Passo {
        chegou: AtomicU64,
        liberado: AtomicU64,
    }
    struct Conta {
        fonte: FileSource,
        total: Arc<AtomicU64>,
        passo: Option<(std::thread::ThreadId, Arc<Passo>)>,
    }
    impl ByteSource for Conta {
        fn len(&self) -> io::Result<u64> {
            self.fonte.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            if let Some((teste, passo)) = &self.passo
                && std::thread::current().id() != *teste
            {
                let esta = passo.chegou.fetch_add(1, Ordering::SeqCst);
                esperar("liberar", || passo.liberado.load(Ordering::SeqCst) > esta);
            }
            let n = self.fonte.read_at(offset, buf)?;
            self.total.fetch_add(n as u64, Ordering::Relaxed);
            Ok(n)
        }
    }
    let gz = comprimir(log(1_000_000).as_bytes());
    let f = gravar(&gz);
    let total = Arc::new(AtomicU64::new(0));
    let passo = Arc::<Passo>::default();
    let conta = |passo| {
        Arc::new(Conta {
            fonte: FileSource::open(f.path()).unwrap(),
            total: total.clone(),
            passo,
        })
    };
    let mut a = Acessos::abrir(f.path(), true).unwrap();
    a.tela = conta(Some((std::thread::current().id(), passo.clone())));
    a.fundo = conta(None);
    a.esquecer_arquivo(); // a passagem usa o acesso da tela
    let p = Pacote::ler(f.path(), a, Formato::Gzip).unwrap();
    let mut d = p.abrir(0).unwrap();
    d.set_filter(padrao("erro"));
    for leitura in 1.. {
        esperar("a passagem", || {
            d.acompanhar().unwrap();
            passo.chegou.load(Ordering::SeqCst) == leitura || !d.falta_texto()
        });
        esperar("o filtro alcançar a passagem", || {
            d.acompanhar().unwrap();
            d.filter_status().unwrap().progresso >= d.passagem().unwrap().progresso
        });
        let _ = d.end_top(50).unwrap();
        if !d.falta_texto() {
            assert!(leitura > 5, "leu tudo de uma vez");
            break;
        }
        passo.liberado.store(leitura, Ordering::SeqCst);
    }
    assert_eq!(d.filter_status().unwrap().total, 1000);
    let vezes = total.load(Ordering::Relaxed) as f64 / gz.len() as f64;
    assert!(vezes < 1.6, "baixou {vezes:.2} vezes o pacote");
}

/// Uma VPN: 30 ms por pedido, 3 MB/s somando todos, e a leitura antecipada do Windows, que ocupa
/// a mesma fila sempre que alguém lê em sequência sem pedir o contrário.
struct Vpn {
    dados: Vec<u8>,
    /// Quando a fila esvazia, e onde terminou a última leitura.
    fila: std::sync::Mutex<(Instant, u64)>,
    antecipa: bool,
    lidos: AtomicU64,
}

impl ByteSource for Vpn {
    fn len(&self) -> io::Result<u64> {
        Ok(self.dados.len() as u64)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let resto = self.dados.get(offset as usize..).unwrap_or_default();
        let n = resto.len().min(buf.len());
        self.lidos.fetch_add(n as u64, Ordering::Relaxed);
        buf[..n].copy_from_slice(&resto[..n]);
        let pronto = {
            let mut fila = self.fila.lock().unwrap();
            let tempo = |n: usize| Duration::from_secs_f64(n as f64 / 3e6);
            let pronto = fila.0.max(Instant::now()) + tempo(n);
            let seguida = std::mem::replace(&mut fila.1, offset + n as u64) == offset;
            let extra = if self.antecipa && seguida { 1 << 20 } else { 0 };
            fila.0 = pronto + tempo(extra);
            pronto
        };
        std::thread::sleep(Duration::from_millis(30) + pronto.duration_since(Instant::now()));
        Ok(n)
    }
}

fn pela_vpn(pacote: Vec<u8>, antecipa: bool) -> (tempfile::NamedTempFile, Acessos, Arc<Vpn>) {
    let f = gravar(&pacote);
    let mut a = Acessos::abrir(f.path(), true).unwrap();
    let vpn = Arc::new(Vpn {
        dados: pacote,
        fila: std::sync::Mutex::new((Instant::now(), 0)),
        antecipa,
        lidos: AtomicU64::new(0),
    });
    (a.tela, a.fundo) = (vpn.clone(), vpn.clone());
    a.esquecer_arquivo();
    (f, a, vpn)
}

/// O pior tempo para mostrar um lugar já lido, enquanto o resto do pacote é baixado.
/// `texto` é o conteúdo do `.gz`, e `entrada` é a que se abre.
fn pior_salto_na_vpn(texto: &[u8], entrada: usize, antecipa: bool) -> Duration {
    let (f, a, vpn) = pela_vpn(comprimir(texto), antecipa);
    let t = Instant::now();
    let p = Pacote::ler(f.path(), a, Formato::Gzip).unwrap();
    p.esperar_lista(Duration::from_secs(5), |e| e.len() > entrada);
    let mut d = p.abrir(entrada).unwrap();
    d.rows(0, 50).unwrap();
    if !antecipa {
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    }
    d.resume_indexing();
    let t = Instant::now();
    while d.len() < 16 << 20 {
        assert!(t.elapsed() < Duration::from_secs(60), "a leitura não anda");
        std::thread::sleep(Duration::from_millis(5));
        d.acompanhar().unwrap();
    }
    assert!(d.falta_texto());
    let mut pior = Duration::ZERO;
    // Do começo até a metade: longe do que a passagem acabou de ler
    for i in [3, 1, 4, 2, 5] {
        d.resume_indexing(); // sem esperar a pausa que a tela pediu
        std::thread::sleep(Duration::from_millis(300));
        let antes = vpn.lidos.load(Ordering::Relaxed);
        let t = Instant::now();
        d.dar_prioridade();
        d.rows(i * (3 << 19), 50).unwrap();
        pior = pior.max(t.elapsed());
        assert!(
            vpn.lidos.load(Ordering::Relaxed) > antes,
            "estava na memória"
        );
    }
    pior
}

#[test]
fn na_vpn_da_para_navegar_enquanto_o_pacote_e_baixado() {
    let texto = log(1_500_000);
    let pior = |antecipa| pior_salto_na_vpn(texto.as_bytes(), 0, antecipa);
    let (sem, com) = (pior(false), pior(true));
    println!("pior salto: {sem:?}; com a leitura antecipada do Windows: {com:?}");
    assert!(sem < Duration::from_millis(1500), "{sem:?}");
    assert!(com > sem, "a simulação não reproduz o problema: {com:?}");
}

#[test]
fn trocar_a_codificacao_durante_a_passagem() {
    let gz = comprimir(log(600_000).as_bytes());
    let f = gravar(&gz);
    let Ok(Conteudo::Texto(mut d)) = abrir_como(f.path(), true) else {
        panic!()
    };
    d.resume_indexing();
    esperar("avançar", || {
        d.acompanhar().unwrap();
        d.len() > 2 << 20
    });
    d.set_encoding(TextEncoding::Windows1252);
    d.resume_indexing();
    terminar(&mut d);
    assert_eq!(d.line_count(), (600_000, true));
    let LineLookup::Found(p) = d.find_line(599_999).unwrap() else {
        panic!()
    };
    assert!(textos(&d, p, 1)[0].starts_with("599999 "));
}

#[test]
fn duas_entradas_sobre_os_mesmos_bytes_abrem() {
    let mut z = criar_zip(&[("a", b"texto a", Deflated), ("b", b"texto b", Deflated)]);
    let (a, b) = (central(&z, 0), central(&z, 1));
    z.copy_within(a + 42..a + 46, b + 42);
    z.copy_within(a + 16..a + 28, b + 16);
    let (_f, p) = lista(&z);
    assert_eq!(tudo(&mut p.abrir(0).unwrap()), ["texto a"]);
    assert_eq!(tudo(&mut p.abrir(1).unwrap()), ["texto a"]);
}

mod sete;
mod tar;
mod temporario;
