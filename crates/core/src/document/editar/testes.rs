use super::*;
use crate::consulta::Consulta;
use crate::salvar::Salvamento;
use proptest::prelude::*;
use std::time::{Duration, Instant};

struct Caso {
    _pasta: tempfile::TempDir,
    caminho: PathBuf,
    d: Document,
}

fn abrir(p: &Path) -> Document {
    let d = Document::open_como(p, false).unwrap();
    esperar(|| d.line_count().1.then_some(()));
    d
}

fn esperar<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(r) = f() {
            return r;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "demorou demais");
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Caso {
    fn novo(bytes: &[u8]) -> Self {
        let pasta = tempfile::tempdir().unwrap();
        let caminho = pasta.path().join("a.log");
        std::fs::write(&caminho, bytes).unwrap();
        let mut d = abrir(&caminho);
        d.permitir_edicao().unwrap();
        Self {
            _pasta: pasta,
            caminho,
            d,
        }
    }

    fn escrever(&mut self, de: u64, ate: u64, texto: &str) -> Feito {
        let c = Cursor {
            ancora: de,
            foco: ate,
        };
        self.d.escrever(c, texto, Modo::Unico).unwrap()
    }

    fn bytes(&self) -> Vec<u8> {
        self.d.ler(0, self.d.len() as usize).unwrap()
    }

    fn textos(&self) -> Vec<String> {
        let linhas = self.d.rows(self.d.inicio(), 100).unwrap();
        linhas.into_iter().map(|l| l.text).collect()
    }

    fn salvar(&self) -> Salvo {
        let s = self.d.salvar(Aceito::default()).unwrap();
        match esperar(|| s.resultado()) {
            Salvamento::Pronto(s) => s,
            _ => panic!("não salvou"),
        }
    }
}

/// O documento editado aparece como apareceria um arquivo com o mesmo conteúdo.
fn conferir_com_novo(d: &Document, bytes: &[u8]) {
    let fonte = Arc::new(crate::source::MemSource(bytes.to_vec()));
    let novo = Document::from_source(fonte, Some(d.enc)).unwrap();
    esperar(|| novo.line_count().1.then_some(()));
    assert_eq!(d.len(), novo.len());
    assert_eq!(d.line_count(), novo.line_count());
    let mut linhas = d.rows(d.inicio(), 10_000).unwrap();
    let vazia = d.linha_vazia_no_fim().unwrap() == 1;
    if vazia {
        let ultima = linhas.pop().unwrap();
        assert_eq!((ultima.offset, &*ultima.text), (d.len(), ""));
        assert_eq!(ultima.line, Some(novo.line_count().0));
    }
    let certas = novo.rows(novo.inicio(), 10_000).unwrap();
    assert_eq!(format!("{linhas:?}"), format!("{certas:?}"));
    for l in &certas {
        assert_eq!(d.snap(l.offset).unwrap(), l.offset);
        let n = l.line.unwrap();
        assert_eq!(d.find_line(n).unwrap(), novo.find_line(n).unwrap());
        assert_eq!(
            d.lines_until(l.offset).unwrap(),
            novo.lines_until(l.offset).unwrap()
        );
        if l.offset > d.inicio() {
            assert_eq!(
                d.move_by(l.offset, -1).unwrap(),
                novo.move_by(l.offset, -1).unwrap()
            );
        }
    }
    let depois = novo.line_count().0 + u64::from(vazia);
    assert_eq!(d.find_line(depois.max(1)).unwrap(), LineLookup::OutOfRange);
}

#[test]
fn escrever_aparece_na_tela_e_nao_no_disco() {
    let mut c = Caso::novo(b"um\ndois\ntres\n");
    assert_eq!(c.textos(), ["um", "dois", "tres", ""]);
    let feito = c.escrever(3, 7, "2\nnovo");
    assert_eq!(feito.cursor, Cursor::em(9));
    assert_eq!(c.textos(), ["um", "2", "novo", "tres", ""]);
    assert_eq!(c.d.line_count(), (4, true));
    assert!(c.d.edicao().unwrap().modificado);
    assert_eq!(std::fs::read(&c.caminho).unwrap(), b"um\ndois\ntres\n");
    c.d.desfazer().unwrap();
    assert!(!c.d.edicao().unwrap().modificado);
    assert_eq!(c.textos(), ["um", "dois", "tres", ""]);
    c.d.refazer().unwrap();
    assert_eq!(c.bytes(), b"um\n2\nnovo\ntres\n");
    c.d.encerrar_edicao();
    assert_eq!(c.d.edicao(), None);
    assert_eq!(c.textos(), ["um", "dois", "tres"]);
    assert_eq!(c.d.len(), 13);
}

#[test]
fn arquivo_vazio_recebe_texto() {
    let mut c = Caso::novo(b"");
    assert_eq!(c.textos(), [""]);
    c.escrever(0, 0, "a\n");
    assert_eq!(c.textos(), ["a", ""]);
    // Sem nenhuma quebra para imitar, vale a do Windows.
    assert_eq!(c.bytes(), b"a\r\n");
    c.escrever(0, 3, "");
    assert_eq!(c.textos(), [""]);
    assert_eq!(c.d.end_top(10).unwrap(), 0);
}

#[test]
fn usa_a_quebra_de_linha_e_a_codificacao_do_arquivo() {
    let mut c = Caso::novo(b"a\r\nb\r\n");
    c.escrever(1, 1, "x\ny\r\nz\rw");
    assert_eq!(c.bytes(), b"ax\r\ny\r\nz\r\nw\r\nb\r\n");

    let mut c = Caso::novo(b"a\nb\n");
    c.escrever(1, 1, "\r\n");
    assert_eq!(c.bytes(), b"a\n\nb\n");

    let mut c = Caso::novo(b"cora\xE7\xE3o\n");
    assert_eq!(c.d.encoding(), TextEncoding::Windows1252);
    c.escrever(0, 0, "é €");
    assert_eq!(c.bytes(), b"\xE9 \x80cora\xE7\xE3o\n");
    let erro = c.d.escrever(Cursor::em(0), "日", Modo::Unico).unwrap_err();
    assert!(erro.contains('日'), "{erro}");
    assert_eq!(c.bytes(), b"\xE9 \x80cora\xE7\xE3o\n");
    // Outra codificação misturaria as duas.
    c.d.set_encoding(TextEncoding::Utf8);
    assert_eq!(c.d.encoding(), TextEncoding::Windows1252);

    let utf16: Vec<u8> = "\u{feff}a\r\nb"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut c = Caso::novo(&utf16);
    // O começo do texto vem depois da marca, que ninguém apaga.
    c.escrever(0, 4, "é\n");
    let certo: Vec<u8> = "\u{feff}é\r\n\r\nb"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(c.bytes(), certo);
}

#[test]
fn byte_sobrando_no_fim_do_utf16_nao_desloca_o_texto() {
    let mut b: Vec<u8> = "\u{feff}ab"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    b.push(b'x');
    let mut c = Caso::novo(&b);
    let fim = c.d.andar(0, Passo::Texto(Direcao::Depois)).unwrap();
    c.escrever(fim, fim, "c");
    let mut certo: Vec<u8> = "\u{feff}abc"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    certo.push(b'x');
    assert_eq!(c.bytes(), certo);
}

#[test]
fn o_cursor_anda_sem_parar_no_meio_de_nada() {
    let texto = "aé😀\r\nfoo  bar.baz\r\n\r\nfim";
    let c = Caso::novo(texto.as_bytes());
    let mut paradas = vec![0];
    loop {
        let p = *paradas.last().unwrap();
        let q = c.d.andar(p, Passo::Caractere(Direcao::Depois)).unwrap();
        if q == p {
            break;
        }
        assert_eq!(c.d.andar(q, Passo::Caractere(Direcao::Antes)).unwrap(), p);
        // Um lugar da tela e a posição dele se correspondem.
        assert_eq!(c.d.posicao(c.d.ponto(q).unwrap()).unwrap(), q);
        paradas.push(q);
    }
    let certas: Vec<u64> = texto
        .char_indices()
        .filter(|(_, c)| *c != '\n')
        .map(|(i, _)| i as u64)
        .chain([texto.len() as u64])
        .collect();
    assert_eq!(paradas, certas);

    let palavras = |mut p: u64, d| {
        let mut v = vec![];
        loop {
            let q = c.d.andar(p, Passo::Palavra(d)).unwrap();
            if q == p {
                return v;
            }
            v.push(q);
            p = q;
        }
    };
    let i = |t: &str| texto.find(t).unwrap() as u64;
    let depois = palavras(i("foo"), Direcao::Depois);
    let fim = texto.len() as u64;
    let quebra = i(".baz") + 4;
    assert_eq!(
        depois,
        [
            i("bar"),
            i(".baz"),
            i("baz"),
            quebra,
            quebra + 2,
            quebra + 4,
            fim
        ]
    );
    let antes = palavras(quebra, Direcao::Antes);
    assert_eq!(antes[..4], [i("baz"), i(".baz"), i("bar"), i("foo")]);

    let linha = |p, d| c.d.andar(p, Passo::Linha(d)).unwrap();
    assert_eq!(linha(i("bar"), Direcao::Antes), i("foo"));
    assert_eq!(linha(i("bar"), Direcao::Depois), quebra);
    assert_eq!(linha(quebra + 2, Direcao::Depois), quebra + 2);
}

#[test]
fn apagar_leva_a_quebra_inteira() {
    let mut c = Caso::novo(b"a\r\nb\r\n");
    let antes = Passo::Caractere(Direcao::Antes);
    let depois = Passo::Caractere(Direcao::Depois);
    c.d.apagar(Cursor::em(3), antes).unwrap();
    assert_eq!(c.bytes(), b"ab\r\n");
    c.d.apagar(Cursor::em(2), depois).unwrap();
    assert_eq!(c.bytes(), b"ab");
    // Nas pontas, não há o que apagar.
    let revisao = c.d.edicao().unwrap().revisao;
    c.d.apagar(Cursor::em(0), antes).unwrap();
    c.d.apagar(Cursor::em(2), depois).unwrap();
    assert_eq!(c.d.edicao().unwrap().revisao, revisao);
    c.d.desfazer().unwrap();
    c.d.desfazer().unwrap();
    assert_eq!(c.bytes(), b"a\r\nb\r\n");
}

#[test]
fn linha_longa_editada() {
    let longa = "é".repeat(30_000);
    let mut c = Caso::novo(format!("a\n{longa}\nb\n").as_bytes());
    c.escrever(10_002, 10_002, "X\nY");
    let certo = c.bytes();
    conferir_com_novo(&c.d, &certo);
    // O fim de cada parte continua na mesma parte.
    for l in c.d.rows(0, 100).unwrap() {
        let fim = c.d.andar(l.offset, Passo::Linha(Direcao::Depois)).unwrap();
        assert_eq!(c.d.snap(fim).unwrap(), l.offset);
    }
}

#[test]
fn quando_nao_da_para_editar() {
    let pasta = tempfile::tempdir().unwrap();
    let p = pasta.path().join("a.log");
    std::fs::write(&p, "um\ndois\n").unwrap();
    let mut d = abrir(&p);
    assert!(d.escrever(Cursor::em(0), "x", Modo::Unico).is_err());
    assert!(d.desfazer().is_none() && d.salvar(Aceito::default()).is_none());
    let termo = Consulta {
        texto: "dois".into(),
        ..Default::default()
    };
    let termo = Arc::new(Padrao::novo(&termo, d.enc).unwrap());
    d.set_filter(Some(termo.clone()));
    assert!(d.permitir_edicao().unwrap_err().contains("filtros"));
    d.set_filter(None);
    d.permitir_edicao().unwrap();
    // Com filtro, apagar uma faixa levaria linhas que ninguém vê.
    d.set_filter(Some(termo));
    assert!(d.escrever(Cursor::em(0), "x", Modo::Unico).is_err());
    assert!(
        d.apagar(Cursor::em(1), Passo::Caractere(Direcao::Antes))
            .is_err()
    );

    let mut d = abrir(&p);
    std::fs::write(&p, "x").unwrap();
    assert!(d.permitir_edicao().unwrap_err().contains("mudou"));

    let fonte = Arc::new(crate::source::MemSource(b"x".to_vec()));
    let mut d = Document::from_source(fonte, None).unwrap();
    assert!(d.permitir_edicao().is_err());
}

#[test]
fn busca_e_filtro_leem_o_texto_editado() {
    let mut c = Caso::novo(b"alfa\nbeta\ngama\n");
    let termo = |t: &str| {
        let consulta = Consulta {
            texto: t.into(),
            ..Default::default()
        };
        Some(Arc::new(
            Padrao::novo(&consulta, TextEncoding::Utf8).unwrap(),
        ))
    };
    c.d.set_search(termo("beta"));
    c.d.jump(0, Sentido::Proxima);
    let achou = |d: &Document| match esperar(|| d.jump_result()) {
        Salto::Achou { posicao, .. } => Some(posicao),
        _ => None,
    };
    assert_eq!(achou(&c.d), Some(5));
    c.escrever(0, 4, "beta 1\nbeta 2");
    c.d.jump(1, Sentido::Proxima);
    assert_eq!(achou(&c.d), Some(7));
    let contadas = esperar(|| c.d.search_status().filter(|a| a.terminou));
    assert_eq!(contadas.total, 3);
    c.d.set_filter(termo("beta"));
    esperar(|| c.d.filter_status().filter(|a| a.terminou));
    let linhas = c.d.filtered_rows(0, 10).unwrap();
    let linhas: Vec<_> = linhas.into_iter().map(|l| (l.line, l.text)).collect();
    let certas = [(Some(0), "beta 1"), (Some(1), "beta 2"), (Some(2), "beta")];
    assert_eq!(linhas, certas.map(|(n, t)| (n, t.to_owned())));
}

#[test]
fn uma_busca_de_antes_da_mudanca_nao_leva_a_outra_linha() {
    let mut c = Caso::novo(b"alfa\nbeta\n");
    let consulta = Consulta {
        texto: "beta".into(),
        ..Default::default()
    };
    c.d.set_search(Some(Arc::new(
        Padrao::novo(&consulta, TextEncoding::Utf8).unwrap(),
    )));
    c.d.jump(0, Sentido::Proxima);
    std::thread::sleep(Duration::from_millis(50));
    c.escrever(0, 0, "uma linha a mais\n");
    assert!(!c.d.jump_pending());
    assert!(c.d.jump_result().is_none());
}

#[test]
fn copia_o_texto_editado() {
    let mut c = Caso::novo(b"um\ndois\ntres\n");
    c.escrever(3, 7, "2");
    c.d.copiar(Faixa {
        de: Ponto::default(),
        ate: c.d.ponto(c.d.len()).unwrap(),
        linhas_inteiras: false,
    });
    let t = Instant::now();
    let copiado = loop {
        if let Some(r) = c.d.copiado() {
            break r;
        }
        assert!(t.elapsed() < Duration::from_secs(10));
    };
    let Copiado::Texto { texto, .. } = copiado else {
        panic!("{copiado:?}");
    };
    assert_eq!(texto.to_string().replace("\r\n", "\n"), "um\n2\ntres\n");
}

#[test]
fn salva_reabre_e_ainda_desfaz() {
    let mut c = Caso::novo(b"um\ndois\ntres\n");
    c.escrever(3, 7, "2");
    let salvo = c.salvar();
    assert_eq!(std::fs::read(&c.caminho).unwrap(), b"um\n2\ntres\n");
    let mut novo = abrir(&c.caminho);
    assert_eq!(novo.continuar_edicao(&c.d, &salvo), Ok(true));
    assert!(!novo.edicao().unwrap().modificado);
    c.d = novo;
    c.d.desfazer().unwrap();
    assert!(c.d.edicao().unwrap().modificado);
    assert_eq!(c.textos(), ["um", "dois", "tres", ""]);
    c.salvar();
    assert_eq!(std::fs::read(&c.caminho).unwrap(), b"um\ndois\ntres\n");
}

#[test]
fn se_outro_arquivo_tomou_o_lugar_o_historico_nao_vai_junto() {
    let mut c = Caso::novo(b"um\ndois\n");
    c.escrever(0, 2, "1");
    let salvo = c.salvar();
    std::fs::rename(&c.caminho, c.caminho.with_extension("1")).unwrap();
    std::fs::write(&c.caminho, "outro conteudo, de outro arquivo\n").unwrap();
    let mut novo = abrir(&c.caminho);
    assert_eq!(novo.continuar_edicao(&c.d, &salvo), Ok(false));
    assert!(!novo.edicao().unwrap().desfazer);
}

#[test]
fn o_original_encurtado_ainda_mostra_o_que_foi_escrito() {
    let mut c = Caso::novo("linha\n".repeat(50_000).as_bytes());
    c.escrever(0, 0, "escrito por mim\n");
    std::fs::write(&c.caminho, "x").unwrap();
    assert!(matches!(
        c.d.conferir().unwrap(),
        Mudanca::Encolheu | Mudanca::Reescrito
    ));
    c.d.cache.esvaziar();
    let linhas = c.d.rows(0, 3).unwrap();
    assert_eq!(linhas[0].text, "escrito por mim");
    // Dá para copiar o que foi escrito, e só isso: o resto não pode virar zeros na cópia.
    let mut copiar = |ate, linhas_inteiras| {
        c.d.copiar(Faixa {
            de: Ponto::default(),
            ate: c.d.ponto(ate).unwrap(),
            linhas_inteiras,
        });
        esperar(|| c.d.copiado())
    };
    let r = copiar(16, false);
    let Copiado::Texto { texto, .. } = r else {
        panic!("{r:?}");
    };
    assert_eq!(texto.to_string().replace("\r\n", "\n"), "escrito por mim\n");
    for (ate, inteiras) in [(22, false), (200_000, false), (16, true)] {
        let r = copiar(ate, inteiras);
        assert!(matches!(r, Copiado::Erro(_)), "{ate}: {r:?}");
    }
    // E não dá para salvar por cima, com zeros no lugar do texto.
    let s = c.d.salvar(Aceito::default()).unwrap();
    let r = esperar(|| s.resultado());
    assert!(matches!(r, Salvamento::Erro { .. }));
    assert_eq!(std::fs::read(&c.caminho).unwrap(), b"x");
}

#[test]
fn linhas_novas_no_disco_nao_mudam_o_que_se_edita() {
    let mut c = Caso::novo(b"um\n");
    c.escrever(0, 0, "zero\n");
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&c.caminho)
        .unwrap();
    std::io::Write::write_all(&mut f, b"dois\n").unwrap();
    let Mudanca::Cresceu { para, .. } = c.d.conferir().unwrap() else {
        panic!();
    };
    assert_eq!(para, 8);
    c.d.acompanhar_ate(para).unwrap();
    assert_eq!(c.textos(), ["zero", "um", ""]);
}

#[test]
fn linhas_inteiras_e_o_que_foi_escrito() {
    let longa = "é".repeat(300_000);
    let mut c = Caso::novo(format!("a\n{longa}\nb").as_bytes());
    let fim = 2 + 600_000 + 1;
    let inteira = |c: &Caso, de, ate| c.d.linhas_inteiras(de, ate).unwrap().unwrap();
    assert_eq!(inteira(&c, 300_000, 500_000), 2..fim);
    assert_eq!(inteira(&c, 0, 0), 0..2);
    assert_eq!(inteira(&c, 2, 2), 2..fim);
    assert_eq!(inteira(&c, 1, fim), 0..fim + 1);
    c.escrever(0, 0, "xyz");
    assert!(c.d.so_o_que_foi_escrito(&(0..3)));
    assert!(!c.d.so_o_que_foi_escrito(&(0..4)));

    let utf16: Vec<u8> = "\u{feff}ab\ncd\n"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let c = Caso::novo(&utf16);
    assert_eq!(inteira(&c, 4, 4), 2..8);
    assert_eq!(inteira(&c, 10, 10), 8..14);
}

#[test]
fn as_posicoes_acompanham_uma_mudanca() {
    let f = Feito {
        pos: 10,
        saiu: 5,
        entrou: 2,
        cursor: Cursor::em(12),
    };
    let certas = [(3, 3), (10, 10), (12, 12), (15, 12), (20, 17)];
    for (antes, depois) in certas {
        assert_eq!(f.mover(antes), depois);
    }
}

fn textinho() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select(vec!["a", "é", "\n", "\r\n", "😀", "bc ", "\t"]),
        0..12,
    )
    .prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn igual_a_um_arquivo_com_o_mesmo_texto(
        inicio in textinho(),
        mudancas in proptest::collection::vec((0u64..60, 0usize..4, textinho(), 0..6u8), 1..12),
        qual in 0..3usize,
    ) {
        let enc = [TextEncoding::Utf8, TextEncoding::Utf16Le, TextEncoding::Utf16Be][qual];
        // Com a marca, a codificação é reconhecida mesmo em um texto curto.
        let bytes = enc.codificar(&format!("\u{feff}{inicio}")).unwrap();
        let mut c = Caso::novo(&bytes);
        prop_assert_eq!(c.d.encoding(), enc);
        let mut desfeitos = vec![c.bytes()];
        for (onde, n, texto, acao) in mudancas {
            let mut de = c.d.andar(0, Passo::Texto(Direcao::Antes)).unwrap();
            for _ in 0..onde {
                de = c.d.andar(de, Passo::Caractere(Direcao::Depois)).unwrap();
            }
            let mut ate = de;
            for _ in 0..n {
                ate = c.d.andar(ate, Passo::Caractere(Direcao::Depois)).unwrap();
            }
            let faixa = Cursor { ancora: de, foco: ate };
            match acao {
                0 => { c.d.apagar(faixa, Passo::Palavra(Direcao::Antes)).unwrap(); }
                1 => { c.d.apagar(Cursor::em(de), Passo::Linha(Direcao::Depois)).unwrap(); }
                _ => { c.d.escrever(faixa, &texto, Modo::Unico).unwrap(); }
            }
            let bytes = c.bytes();
            conferir_com_novo(&c.d, &bytes);
            if desfeitos.last() != Some(&bytes) {
                desfeitos.push(bytes);
            }
        }
        let ultimo = desfeitos.last().cloned().unwrap();
        while c.d.desfazer().is_some() {
            let bytes = c.bytes();
            conferir_com_novo(&c.d, &bytes);
        }
        prop_assert_eq!(&c.bytes(), &desfeitos[0]);
        while c.d.refazer().is_some() {}
        prop_assert_eq!(&c.bytes(), &ultimo);
        c.salvar();
        prop_assert_eq!(std::fs::read(&c.caminho).unwrap(), ultimo);
    }
}

/// Com os tempos de verdade: leva uns 15 segundos.
#[test]
fn na_rede_salva_depois_de_esperar_o_servidor() {
    let pasta = tempfile::tempdir().unwrap();
    let caminho = pasta.path().join("a.log");
    std::fs::write(&caminho, "um\ndois\n").unwrap();
    let mut d = Document::open_como(&caminho, true).unwrap();
    d.permitir_edicao().unwrap();
    d.escrever(Cursor::em(0), "x", Modo::Unico).unwrap();
    let inicio = Instant::now();
    let s = d.salvar(Aceito::default()).unwrap();
    esperar(|| s.conferindo().then_some(()));
    // As conferências da tela não atrapalham a espera.
    let r = esperar(|| {
        assert!(!d.descansar(false) || !s.conferindo());
        s.resultado()
    });
    assert!(matches!(r, Salvamento::Pronto(_)), "{r:?}");
    assert!(inicio.elapsed() >= crate::solto::Tempos::default().esfriar);
    assert_eq!(std::fs::read(&caminho).unwrap(), b"xum\ndois\n");
    assert_eq!(d.rows(0, 1).unwrap()[0].text, "xum");
}
