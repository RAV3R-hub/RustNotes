use super::*;

fn consulta(texto: &str, regex: bool, diferenciar_maiusculas: bool) -> Consulta {
    Consulta {
        texto: texto.into(),
        regex,
        diferenciar_maiusculas,
    }
}

fn padrao(t: &str, regex: bool, enc: TextEncoding) -> Padrao {
    Padrao::novo(&consulta(t, regex, false), enc).unwrap()
}

#[test]
fn encontra_em_todas_as_codificacoes() {
    assert!(padrao("CONEXÃO", false, TextEncoding::Utf8).casa("erro de conexão".as_bytes()));
    assert!(padrao("ação", false, TextEncoding::Windows1252).casa(b"a\xE7\xE3o"));
    let le: Vec<u8> = "ação".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(padrao("ação", false, TextEncoding::Utf16Le).casa(&le));
    let be: Vec<u8> = "ação".encode_utf16().flat_map(u16::to_be_bytes).collect();
    assert!(padrao("AÇÃO", false, TextEncoding::Utf16Be).casa(&be));
}

#[test]
fn texto_comum_nao_vira_regex() {
    let p = padrao("a.c", false, TextEncoding::Utf8);
    assert!(p.casa(b"xa.cx") && !p.casa(b"abc"));
}

#[test]
fn diferencia_maiusculas_so_quando_pedido() {
    let p = |d| Padrao::novo(&consulta("ERROR", false, d), TextEncoding::Utf8).unwrap();
    assert!(p(false).casa(b"error") && p(true).casa(b"ERROR"));
    assert!(!p(true).casa(b"error"));
}

#[test]
fn regex_invalida_explica() {
    let e = Padrao::novo(&consulta("(", true, false), TextEncoding::Utf8).err();
    assert!(e.unwrap().starts_with("Regex inválida"));
}

#[test]
fn regex_grande_demais() {
    let c = consulta("(a{1000}){1000}", true, false);
    let e = Padrao::novo(&c, TextEncoding::Utf8).err().unwrap();
    assert!(e.contains("grande demais"), "{e}");
    // Um texto comum enorme também não pode consumir memória sem limite
    let c = consulta(&"x".repeat(5 << 20), false, false);
    assert!(Padrao::novo(&c, TextEncoding::Utf8).is_err());
}

#[test]
fn bytes_invalidos_nao_atrapalham() {
    assert!(padrao("erro", false, TextEncoding::Utf8).casa(b"\xFF\x00 erro \xC3"));
}

#[test]
fn destaca_todas_as_ocorrencias() {
    let p = padrao("ão", false, TextEncoding::Utf8);
    assert_eq!(p.destaques("não, então"), [1..4, 9..12]);
    // Ocorrências vazias não têm o que destacar
    assert!(
        padrao("x*", true, TextEncoding::Utf8)
            .destaques("abc")
            .is_empty()
    );
}
