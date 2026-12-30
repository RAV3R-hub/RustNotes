//! O filtro de período em um documento inteiro.

use std::sync::atomic::Ordering;

use super::*;
use crate::consulta::Consulta;
use crate::copia::Ponto;
use crate::criterio::Campos;
use crate::logs_de_teste::{Fabricado, inicio};
use crate::pacote::{Conteudo, abrir_como};

const LINHAS: u64 = 300_000; // 30 MB

fn esperar(o_que: &str, mut cond: impl FnMut() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < Duration::from_secs(60), "demorou: {o_que}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Na rede, para que as linhas não sejam numeradas e só o filtro leia o arquivo.
fn doc(fonte: &Arc<Fabricado>) -> Document {
    Document::da_rede(fonte.clone(), fonte.clone(), None).unwrap()
}

fn periodo(d: &Document, de: Option<i64>, ate: Option<i64>) -> Criterios {
    Criterios {
        textos: Vec::new(),
        registro: Some(Arc::new(Registro {
            formato: d.reconhecido().data.unwrap(),
            de: de.map(|t| inicio() + t),
            ate: ate.map(|t| inicio() + t),
            campos: Campos::default(),
        })),
    }
}

fn texto(t: &str) -> Arc<Padrao> {
    let c = Consulta {
        texto: t.into(),
        ..Default::default()
    };
    Arc::new(Padrao::novo(&c, TextEncoding::Utf8).unwrap())
}

fn terminar(d: &Document) -> Andamento {
    esperar("filtro", || d.filter_status().unwrap().terminou);
    let a = d.filter_status().unwrap();
    assert_eq!((a.progresso, &a.erro), (1.0, &None));
    a
}

fn posicoes(d: &Document) -> Vec<u64> {
    let n = d.filter_status().unwrap().total as usize;
    let linhas = d.filtered_rows(0, n).unwrap();
    linhas.iter().map(|l| l.offset / 100).collect()
}

#[test]
fn le_so_o_periodo_e_examina_tudo_se_pedirem() {
    // Uma linha por segundo; a cada três, uma sem data.
    // A última do período é uma delas.
    let fonte = Fabricado::novo(LINHAS, |i| (i % 3 != 2).then_some(i as i64 * 1000));
    let d = doc(&fonte);
    let antes = fonte.ler_lidos();
    d.filtrar(periodo(&d, Some(90_000_000), Some(90_100_500)));
    let a = terminar(&d);
    assert_eq!((a.leitura, a.total), (Leitura::SoOPeriodo, 102));
    assert!(a.acaba_antes);
    let lidos = fonte.ler_lidos() - antes;
    assert!(lidos < 6 << 20, "{lidos}");
    let esperado: Vec<u64> = (90_000..=90_101).collect();
    assert_eq!(posicoes(&d), esperado);
    assert_eq!(d.filtered_at(0).unwrap(), Some(0));
    assert_eq!(d.filtered_at(9_005_000).unwrap(), Some(50));
    assert_eq!(d.filtered_at(LINHAS * 100).unwrap(), Some(102));

    d.examinar_tudo();
    let a = terminar(&d);
    assert_eq!((a.leitura, a.total), (Leitura::Tudo, 102));
    assert!(fonte.ler_lidos() - antes > 30 << 20);
    assert_eq!(posicoes(&d), esperado);
}

#[test]
fn busca_e_copia_valem_so_no_periodo() {
    let fonte = Fabricado::novo(LINHAS, |i| Some(i as i64 * 1000));
    let mut d = doc(&fonte);
    d.set_search(Some(texto("n90")));
    let mut c = periodo(&d, Some(90_010_000), Some(90_013_000));
    d.filtrar(c.clone());
    // O salto espera o período ser achado e não lê o arquivo inteiro.
    let antes = fonte.ler_lidos();
    let saltar = |de, sentido| {
        d.jump(de, sentido);
        let mut r = None;
        esperar("salto", || {
            r = d.jump_result();
            r.is_some()
        });
        r.unwrap()
    };
    let achou = |linha: u64, deu_a_volta| Salto::Achou {
        posicao: linha * 100,
        deu_a_volta,
    };
    assert_eq!(saltar(0, Sentido::Proxima), achou(90_010, false));
    assert!(fonte.ler_lidos() - antes < 8 << 20);
    assert_eq!(saltar(9_001_301, Sentido::Proxima), achou(90_010, true));
    assert_eq!(saltar(0, Sentido::Anterior), achou(90_013, true));
    terminar(&d);
    esperar("busca", || d.search_status().unwrap().terminou);
    assert_eq!(d.search_status().unwrap().total, 4);

    let ponto = |linha| Ponto {
        linha,
        caractere: 0,
    };
    d.copiar(Faixa {
        de: ponto(0),
        ate: ponto(d.len()),
        linhas_inteiras: false,
    });
    let mut copiado = None;
    esperar("cópia", || {
        copiado = d.copiado();
        copiado.is_some()
    });
    let Some(Copiado::Texto { texto: t, .. }) = copiado else {
        panic!("{copiado:?}");
    };
    let linhas: Vec<String> = t.to_string().lines().map(str::to_owned).collect();
    assert_eq!(linhas.len(), 4);
    assert!(linhas[0].trim_end().ends_with("n90010"));

    c.textos.push(texto("n90012"));
    d.filtrar(c);
    terminar(&d);
    assert_eq!(posicoes(&d), [90_012]);
}

#[test]
fn desordem_vista_antes_de_ler() {
    // A segunda metade repete as horas da primeira.
    let fonte = Fabricado::novo(LINHAS, |i| Some((i % 150_000) as i64 * 1000));
    let d = doc(&fonte);
    d.filtrar(periodo(&d, Some(90_000_000), Some(90_010_000)));
    let a = terminar(&d);
    assert_eq!((a.leitura, a.total), (Leitura::Desordem, 22));
    // Pedir tudo de novo não esconde o aviso.
    d.examinar_tudo();
    assert_eq!(terminar(&d).leitura, Leitura::Desordem);
}

#[test]
fn desordem_que_so_aparece_ao_ler_o_periodo() {
    // Perto da linha 90.000, poucas linhas voltam 60 s: as conferências não passam por elas.
    let tempo = |i: u64| {
        let atraso = if (90_050..90_060).contains(&i) { 60 } else { 0 };
        Some((i as i64 - atraso) * 1000)
    };
    let fonte = Fabricado::novo(LINHAS, tempo);
    let d = doc(&fonte);
    d.filtrar(periodo(&d, Some(89_980_000), Some(90_100_000)));
    let a = terminar(&d);
    assert_eq!((a.leitura, a.total), (Leitura::Desordem, 121));
    assert!(fonte.ler_lidos() > 30 << 20, "não leu tudo");
}

#[test]
fn fuso_que_muda_avisa() {
    let fonte = Fabricado::novo(LINHAS, |i| Some(i as i64 * 1000));
    let texto = |de, n| {
        let mut b = vec![0; n];
        fonte.read_at(de, &mut b).unwrap();
        String::from_utf8(b).unwrap()
    };
    let meio = 15_000_000;
    let mudado = texto(0, meio) + &texto(meio as u64, meio).replace("-0300", "-0200");
    let d = Document::from_source(Arc::new(MemSource(mudado.into_bytes())), None).unwrap();
    d.filtrar(periodo(&d, Some(10_000), Some(20_000)));
    let a = terminar(&d);
    assert_eq!((a.leitura, a.total), (Leitura::FusoMuda, 11));
}

#[test]
fn o_que_chega_depois_continua_sendo_conferido() {
    // Depois da linha 300.000, o relógio volta para dentro do período.
    let tempo = |i: u64| {
        let i = if i >= LINHAS + 100 { i - 210_000 } else { i };
        Some(i as i64 * 1000)
    };
    let fonte = Fabricado::novo(LINHAS, tempo);
    let mut d = doc(&fonte);
    d.filtrar(periodo(&d, Some(90_000_000), Some(90_150_000)));
    assert_eq!(terminar(&d).total, 151);
    let mut crescer = |para: u64| {
        fonte.linhas.store(para, Ordering::Relaxed);
        d.acompanhar_ate(para * 100).unwrap();
        terminar(&d)
    };
    let a = crescer(LINHAS + 100);
    assert_eq!((a.leitura, a.total), (Leitura::SoOPeriodo, 151));
    let a = crescer(LINHAS + 200);
    assert_eq!((a.leitura, a.total), (Leitura::Desordem, 151 + 51));
}

#[test]
fn sem_fim_as_linhas_novas_entram() {
    let fonte = Fabricado::novo(LINHAS, |i| Some(i as i64 * 1000));
    let mut d = doc(&fonte);
    d.filtrar(periodo(&d, Some(299_990_000), None));
    let a = terminar(&d);
    assert_eq!((a.total, a.acaba_antes), (10, false));
    fonte.linhas.store(LINHAS + 5, Ordering::Relaxed);
    d.acompanhar_ate((LINHAS + 5) * 100).unwrap();
    let a = terminar(&d);
    assert_eq!((a.leitura, a.total), (Leitura::SoOPeriodo, 15));
}

#[test]
fn datas_do_documento() {
    let fonte = Fabricado::novo(LINHAS, |i| (i % 10 == 5).then_some(i as i64 * 1000));
    let d = doc(&fonte);
    let em = |linha: u64| d.data_em(linha * 100).unwrap().map(|t| t - inicio());
    assert_eq!(em(15), Some(15_000));
    assert_eq!(em(19), Some(15_000), "a linha segue a anterior");
    assert_eq!(em(0), Some(5000), "antes da primeira, vale ela");
    assert_eq!(em(LINHAS + 9), Some(299_995_000));
    let extremas = d.datas_extremas().unwrap().unwrap();
    assert_eq!(extremas, (inicio() + 5000, inicio() + 299_995_000));

    let sem = Document::from_source(Arc::new(MemSource(b"a\nb\n".to_vec())), None).unwrap();
    assert_eq!(sem.reconhecido(), Reconhecido::default());
    assert_eq!(sem.data_em(0).unwrap(), None);
    assert_eq!(sem.datas_extremas().unwrap(), None);
}

/// O texto de `n` linhas, uma por segundo.
fn inventado(n: u64) -> Vec<u8> {
    let fonte = Fabricado::novo(n, |i| Some(i as i64 * 1000));
    let mut b = vec![0; n as usize * 100];
    fonte.read_at(0, &mut b).unwrap();
    b
}

#[test]
fn na_rede_o_pacote_para_depois_do_periodo() {
    let texto = inventado(400_000); // 40 MB
    let gz = crate::pacote::fluxo::testes::comprimir(&texto);
    let mut f = tempfile::NamedTempFile::new().unwrap();
    std::io::Write::write_all(&mut f, &gz).unwrap();
    let abrir = |rede| match abrir_como(f.path(), rede).unwrap() {
        Conteudo::Texto(d) => *d,
        Conteudo::Lista(_) => panic!("virou lista"),
    };
    let terminar = |d: &mut Document| {
        esperar("filtro", || {
            d.acompanhar().unwrap();
            d.filter_status().unwrap().terminou
        });
        d.filter_status().unwrap()
    };
    let mut d = abrir(true);
    d.filtrar(periodo(&d, Some(50_000_000), Some(50_010_000)));
    let a = terminar(&mut d);
    assert_eq!((a.leitura, a.total), (Leitura::SoOPeriodo, 11));
    std::thread::sleep(Duration::from_millis(200));
    d.acompanhar().unwrap();
    assert!(d.falta_texto() && d.len() < 30 << 20, "{}", d.len());
    assert!(d.filter_status().unwrap().terminou);
    assert_eq!(posicoes(&d), (50_000..=50_010).collect::<Vec<_>>());
    d.examinar_tudo();
    let a = terminar(&mut d);
    assert_eq!((a.leitura, a.total), (Leitura::Tudo, 11));
    assert_eq!(d.len(), texto.len() as u64);

    // Depois de descompactado, vale o atalho; antes, o texto é lido conforme aparece.
    let mut d = abrir(false);
    d.filtrar(periodo(&d, Some(50_000_000), Some(50_010_000)));
    assert_eq!(terminar(&mut d).total, 11);
    esperar("texto", || {
        d.acompanhar().unwrap();
        !d.falta_texto()
    });
    d.filtrar(periodo(&d, Some(70_000_000), Some(70_010_000)));
    let a = terminar(&mut d);
    assert_eq!((a.leitura, a.total), (Leitura::SoOPeriodo, 11));
    assert_eq!(posicoes(&d), (70_000..=70_010).collect::<Vec<_>>());
}

#[test]
fn cabecalho_da_linha_ou_do_registro_dela() {
    use crate::logs_de_teste::{codificar, linha};
    let campos = |n: u32| {
        let [pid, thread, sessao] = [100 + n % 3, 2000 + n % 5, n % 4];
        [
            format!("{pid:06}"),
            format!("{thread}"),
            format!("AS-{sessao}"),
        ]
    };
    let longa = "ç".repeat(100_000);
    let partes = [
        "sem data\n".to_owned(),
        linha(inicio(), 1, "um") + "\r\n",
        "\tpilha\n\n".to_owned(),
        linha(inicio() + 5, 2, &longa) + "\n",
        "2026-01-02 00:00:09 INFO sem colunas\n".to_owned(),
        "x\n".repeat(600_000),
    ];
    for enc in [
        TextEncoding::Utf8,
        TextEncoding::Windows1252,
        TextEncoding::Utf16Le,
        TextEncoding::Utf16Be,
    ] {
        let mut posicoes = vec![0u64];
        let mut bytes = Vec::new();
        for p in &partes {
            bytes.extend(codificar(p, enc));
            posicoes.push(bytes.len() as u64);
        }
        let mut d = Document::from_source(Arc::new(MemSource(bytes)), None).unwrap();
        d.set_encoding(enc);
        let em = |p: u64| {
            d.cabecalho_em(p)
                .unwrap()
                .map(|c| (c.instante - inicio(), c.campos))
        };
        assert_eq!(em(0), None, "antes do primeiro cabeçalho: {enc:?}");
        assert_eq!(em(posicoes[1]), Some((0, Some(campos(1)))));
        assert_eq!(em(posicoes[2]), Some((0, Some(campos(1)))), "continuação");
        assert_eq!(em(posicoes[3]), Some((5, Some(campos(2)))));
        let meio = (posicoes[3] + 50_000) & !1;
        assert_eq!(em(meio), Some((5, Some(campos(2)))), "parte da linha");
        assert_eq!(em(posicoes[4]), Some((9000, None)));
        assert_eq!(em(posicoes[5]), Some((9000, None)));
        let longe = codificar("x\n", enc).len() as u64 * 599_990;
        assert_eq!(em(posicoes[5] + longe), None, "mais de 1 MB depois");
    }
}
