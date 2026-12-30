use proptest::prelude::*;

use super::*;
use crate::source::MemSource;

struct Cena {
    e: Edicao,
    _pasta: tempfile::TempDir,
}

fn cena(texto: &[u8], na_memoria: usize) -> Cena {
    let pasta = tempfile::tempdir().unwrap();
    let escrito = Arc::new(Escrito::com_limite(pasta.path().join("t"), na_memoria));
    let base = Arc::new(MemSource(texto.to_vec()));
    let e = Edicao::nova(Editado::novo(base, texto.len() as u64, escrito));
    Cena { e, _pasta: pasta }
}

impl Cena {
    fn texto(&self) -> Vec<u8> {
        let t = &self.e.texto;
        assert!(t.pecas.iter().all(|p| p.n > 0));
        t.ler(0, usize::MAX).unwrap()
    }

    fn trocar(&mut self, faixa: Range<u64>, dados: &str, modo: Modo) {
        let antes = Cursor {
            ancora: faixa.start,
            foco: faixa.end,
        };
        let quebras = dados.matches('\n').count() as u64;
        let dados = dados.as_bytes();
        self.e.trocar(faixa, dados, quebras, modo, antes).unwrap();
    }
}

#[test]
fn digitar_seguido_e_desfeito_junto() {
    let mut c = cena(b"abcdef", 100);
    for (i, l) in ["x", "y", "z"].iter().enumerate() {
        let p = 3 + i as u64;
        c.trocar(p..p, l, Modo::Digitar);
    }
    assert_eq!(c.texto(), b"abcxyzdef");
    assert_eq!(c.e.texto.pecas.len(), 3, "o que foi digitado é um pedaço");
    c.e.separar();
    c.trocar(6..6, "!", Modo::Digitar);
    assert_eq!(c.e.desfazer().unwrap().cursor, Cursor::em(6));
    assert_eq!(c.texto(), b"abcxyzdef");
    assert_eq!(c.e.desfazer().unwrap().cursor, Cursor::em(3));
    assert_eq!(c.texto(), b"abcdef");
    assert!(!c.e.modificado());
    assert_eq!(c.e.texto.pecas.len(), 1, "os pedaços voltam a ser um só");
    assert_eq!(c.e.desfazer(), None);
    assert_eq!(c.e.refazer().unwrap().cursor, Cursor::em(6));
    assert_eq!(c.e.refazer().unwrap().cursor, Cursor::em(7));
    assert_eq!(c.texto(), b"abcxyz!def");
}

#[test]
fn apagar_para_os_dois_lados() {
    let mut c = cena(b"abcdef", 100);
    c.trocar(3..4, "", Modo::ApagarAntes);
    c.trocar(2..3, "", Modo::ApagarAntes);
    assert_eq!(c.texto(), b"abef");
    c.trocar(2..3, "", Modo::ApagarDepois);
    c.trocar(2..3, "", Modo::ApagarDepois);
    assert_eq!(c.texto(), b"ab");
    c.e.desfazer();
    assert_eq!(c.texto(), b"abef");
    c.e.desfazer();
    assert_eq!(c.texto(), b"abcdef");
}

#[test]
fn sabe_quando_esta_como_no_disco() {
    let mut c = cena(b"abc", 100);
    c.trocar(0..0, "1", Modo::Digitar);
    c.e.salvo_com = Some(1);
    assert!(!c.e.modificado());
    // Não se junta ao que já foi salvo.
    c.trocar(1..1, "2", Modo::Digitar);
    assert!(c.e.modificado());
    c.e.desfazer();
    assert!(!c.e.modificado());
    c.e.desfazer();
    assert!(c.e.modificado());
    // Um caminho novo: o que foi salvo não volta mais.
    c.trocar(0..0, "9", Modo::Unico);
    assert!(c.e.modificado());
    c.e.desfazer();
    assert!(c.e.modificado());
}

#[test]
fn as_mudancas_mais_antigas_sao_esquecidas() {
    let mut c = cena(b"", 100);
    c.e.limite = 3;
    for i in 0..5 {
        c.trocar(i..i, "a", Modo::Unico);
    }
    while c.e.desfazer().is_some() {}
    assert_eq!(c.texto(), b"aa");
    assert!(c.e.modificado(), "o começo não volta mais");
}

#[test]
fn o_que_nao_cabe_na_memoria_vai_para_o_disco_e_some_no_fim() {
    let mut c = cena(b"[]", 1000);
    let pasta = c.e.texto.escrito.pasta.clone();
    let grande = "linha colada\n".repeat(1000);
    c.trocar(1..1, "pequeno", Modo::Unico);
    assert!(!pasta.exists());
    c.trocar(8..8, &grande, Modo::Unico);
    c.trocar(1..1, "outro", Modo::Unico);
    assert_eq!(std::fs::read_dir(&pasta).unwrap().count(), 1);
    assert_eq!(c.texto(), format!("[outropequeno{grande}]").as_bytes());
    c.e = Edicao::nova(Editado::novo(
        Arc::new(MemSource(Vec::new())),
        0,
        Arc::new(Escrito::novo(PathBuf::new())),
    ));
    assert_eq!(std::fs::read_dir(&pasta).unwrap().count(), 0);
}

#[test]
fn sem_poder_gravar_o_temporario_nada_muda() {
    let mut c = cena(b"abc", 4);
    let pasta = c.e.texto.escrito.pasta.clone();
    // Um arquivo no lugar da pasta.
    std::fs::write(&pasta, "x").unwrap();
    c.trocar(1..1, "12", Modo::Digitar);
    let r = c.e.trocar(3..3, b"muito", 0, Modo::Unico, Cursor::em(3));
    assert!(r.is_err());
    assert_eq!(c.texto(), b"a12bc");
    c.trocar(3..3, "34", Modo::Unico);
    assert_eq!(c.texto(), b"a1234bc");
}

#[test]
fn se_o_original_encolhe_a_leitura_falha_em_vez_de_mostrar_menos() {
    let mut c = cena(b"abcdef", 100);
    c.trocar(0..0, "x", Modo::Unico);
    let menor = c.e.texto.com_base(Arc::new(MemSource(b"abc".to_vec())));
    assert_eq!(menor.ler(0, 4).unwrap(), b"xabc");
    let erro = menor.ler(0, 7).unwrap_err();
    assert_eq!(erro.kind(), io::ErrorKind::UnexpectedEof);
}

#[test]
fn depois_de_salvar_ainda_da_para_desfazer() {
    let mut c = cena(b"abcdef", 100);
    c.trocar(1..4, "XY", Modo::Unico);
    c.trocar(0..0, "z", Modo::Unico);
    c.e.desfazer();
    let salvo = c.texto();
    let base = Arc::new(MemSource(salvo.clone()));
    let (e, levou) = c.e.continuar_em(base, salvo.len() as u64).unwrap();
    assert!(levou && !e.modificado());
    c.e = e;
    c.e.refazer();
    assert_eq!(c.texto(), b"zaXYef");
    c.e.desfazer();
    c.e.desfazer();
    assert_eq!(c.texto(), b"abcdef");
    assert!(c.e.modificado());
}

#[derive(Clone, Debug)]
enum Passo {
    Trocar(prop::sample::Index, usize, String, usize),
    Desfazer,
    Refazer,
}

fn passo() -> impl Strategy<Value = Passo> {
    let trocar = (
        any::<prop::sample::Index>(),
        0..12usize,
        "[a-c\n]{0,9}",
        0..4usize,
    );
    prop_oneof![
        6 => trocar.prop_map(|(i, n, t, m)| Passo::Trocar(i, n, t, m)),
        2 => Just(Passo::Desfazer),
        1 => Just(Passo::Refazer),
    ]
}

const MODOS: [Modo; 4] = [
    Modo::Digitar,
    Modo::ApagarAntes,
    Modo::ApagarDepois,
    Modo::Unico,
];

proptest! {
    /// O mesmo que em um texto comum, com todas as versões anteriores guardadas.
    #[test]
    fn igual_a_um_modelo_simples(
        inicial in "[x-z\n]{0,60}",
        na_memoria in 0..40usize,
        passos in prop::collection::vec(passo(), 0..60),
    ) {
        let mut c = cena(inicial.as_bytes(), na_memoria);
        let mut versoes = vec![inicial.into_bytes()];
        let mut atual = 0;
        for p in passos {
            match p {
                Passo::Trocar(i, n, texto, modo) => {
                    let mut v: Vec<u8> = versoes[atual].clone();
                    let de = i.index(v.len() + 1);
                    let ate = (de + n).min(v.len());
                    if de == ate && texto.is_empty() {
                        continue;
                    }
                    v.splice(de..ate, texto.bytes());
                    let antes = c.e.feitas.len();
                    c.trocar(de as u64..ate as u64, &texto, MODOS[modo]);
                    // Se ela se uniu à anterior, a versão do meio deixa de existir.
                    let uniu = c.e.feitas.len() == antes;
                    atual += usize::from(!uniu);
                    versoes.drain(atual..);
                    versoes.push(v);
                }
                Passo::Desfazer => {
                    prop_assert_eq!(c.e.desfazer().is_some(), atual > 0);
                    atual = atual.saturating_sub(1);
                }
                Passo::Refazer => {
                    let tem = atual + 1 < versoes.len();
                    prop_assert_eq!(c.e.refazer().is_some(), tem);
                    atual += usize::from(tem);
                }
            }
            prop_assert_eq!(&c.texto(), &versoes[atual]);
            prop_assert_eq!(c.e.texto.tamanho(), versoes[atual].len() as u64);
        }
        while c.e.desfazer().is_some() {}
        prop_assert_eq!(&c.texto(), &versoes[0]);
        prop_assert!(!c.e.modificado());
    }
}
