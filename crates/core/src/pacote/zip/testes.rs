use super::*;

#[test]
fn tabela_de_nomes_antigos() {
    assert_eq!(
        cp850(b"relat\xA2rio de vers\xC6o.log"),
        "relatório de versão.log"
    );
    assert_eq!(cp850(&[0x80, 0xFF]), "Ç\u{A0}");
}

#[test]
fn campo_do_zip64_so_troca_o_que_nao_coube() {
    let mut z = Interna {
        cabecalho: u32::MAX.into(),
        compactado: 5,
        tamanho: u32::MAX.into(),
        crc: 0,
        metodo: 0,
    };
    let dados = [7u64.to_le_bytes(), 9u64.to_le_bytes()].concat();
    z.ampliar(&dados);
    assert_eq!((z.tamanho, z.compactado, z.cabecalho), (7, 5, 9));
}

/// Um instalador tem um programa antes do pacote, e as posições declaradas ficam erradas.
#[test]
fn algo_antes_do_pacote_desloca_as_posicoes() {
    use crate::source::MemSource;
    use ::zip::write::{SimpleFileOptions, ZipWriter};
    use std::io::Write;

    let mut z = ZipWriter::new(io::Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(::zip::CompressionMethod::Stored);
    for nome in ["a", "b"] {
        z.start_file(nome, o).unwrap();
        z.write_all(nome.as_bytes()).unwrap();
    }
    z.set_comment("PK\x05\x06 dentro do comentário, com mais de vinte e dois bytes")
        .unwrap();
    let z = z.finish().unwrap().into_inner();
    let fonte: Arc<dyn ByteSource> = Arc::new(MemSource([vec![7; 1000], z].concat()));
    let lista = listar(&fonte).unwrap();
    assert_eq!(lista.entradas.len(), 2);
    for (i, letra) in lista.internas.iter().zip([b"a", b"b"]) {
        let (faixa, None) = i.onde(&*fonte).unwrap() else {
            panic!()
        };
        assert_eq!(ler(&*fonte, faixa.start, 1).unwrap(), letra);
        assert_eq!(faixa.end - faixa.start, 1);
    }
}
