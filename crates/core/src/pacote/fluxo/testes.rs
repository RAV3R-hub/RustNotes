use std::io::Write;

use flate2::Compression;
use flate2::write::GzEncoder;
use proptest::prelude::*;
use proptest::sample::Index;

use super::*;
use crate::pacote::pontos::Pontos;
use crate::source::MemSource;

pub(crate) fn comprimir(texto: &[u8]) -> Vec<u8> {
    let mut g = GzEncoder::new(Vec::new(), Compression::new(6));
    g.write_all(texto).unwrap();
    g.finish().unwrap()
}

/// Entrega poucos bytes por vez, como uma rede ruim.
struct AosPoucos(MemSource, usize);
impl ByteSource for AosPoucos {
    fn len(&self) -> io::Result<u64> {
        self.0.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.1);
        self.0.read_at(offset, &mut buf[..n])
    }
}

fn fonte(dados: &[u8], por_vez: usize) -> Arc<dyn ByteSource> {
    Arc::new(AosPoucos(MemSource(dados.to_vec()), por_vez))
}

/// Lê até o fim e devolve também o erro, se houver.
fn ler_tudo(f: &mut Fluxo) -> (Vec<u8>, io::Result<()>) {
    let mut saida = Vec::new();
    loop {
        match f.proximo(false) {
            Ok(true) => saida.extend_from_slice(f.trecho()),
            Ok(false) => return (saida, Ok(())),
            Err(e) => return (saida, Err(e)),
        }
    }
}

fn abrir(dados: &[u8], metodo: Metodo) -> Fluxo {
    Fluxo::novo(fonte(dados, usize::MAX), 0..dados.len() as u64, metodo).conferindo(None)
}

fn descompactar(gz: &[u8]) -> (Vec<u8>, io::Result<()>) {
    ler_tudo(&mut abrir(gz, Metodo::Gzip))
}

/// Uma passagem que guarda pontos a cada `passo` bytes de texto.
fn passar(dados: &[u8], metodo: Metodo, passo: u64, por_vez: usize) -> (Vec<u8>, Pontos) {
    let mut pontos = Pontos::com_passo(&(0..dados.len() as u64), 8 << 20, passo, u64::MAX);
    let mut f = Fluxo::novo(fonte(dados, por_vez), 0..dados.len() as u64, metodo);
    let mut texto = Vec::new();
    while f.proximo(pontos.quer(&f)).unwrap() {
        texto.extend_from_slice(f.trecho());
        pontos.aproveitar(&f);
    }
    (texto, pontos)
}

fn retomar(dados: &[u8], metodo: Metodo, pontos: &Pontos, de: u64, por_vez: usize) -> Vec<u8> {
    let faixa = 0..dados.len() as u64;
    let p = pontos.antes_de(de);
    assert!(p.fora <= de);
    let mut f = Fluxo::retomar(fonte(dados, por_vez), faixa, metodo, &p).unwrap();
    let (texto, r) = ler_tudo(&mut f);
    r.unwrap();
    texto[(de - p.fora) as usize..].to_vec()
}

/// Mistura de trechos repetitivos e aleatórios, para ter blocos de todos os tipos.
fn conteudo() -> impl Strategy<Value = Vec<u8>> {
    let parte = prop_oneof![
        (any::<u8>(), 1..40_000usize).prop_map(|(b, n)| vec![b; n]),
        proptest::collection::vec(any::<u8>(), 0..20_000),
        ("[a-z ]{1,60}\n", 1..2000usize).prop_map(|(s, n)| s.repeat(n).into_bytes()),
    ];
    proptest::collection::vec(parte, 0..8).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn retomar_equivale_a_ler_do_inicio(
        partes in proptest::collection::vec(conteudo(), 1..4),
        de in any::<Index>(),
        por_vez in prop_oneof![Just(1usize), Just(7), Just(4096), Just(usize::MAX)],
    ) {
        let gz: Vec<u8> = partes.iter().flat_map(|p| comprimir(p)).collect();
        let texto = partes.concat();
        let (lido, pontos) = passar(&gz, Metodo::Gzip, 16 << 10, por_vez);
        prop_assert!(lido == texto);
        let de = de.index(texto.len() + 1);
        prop_assert!(retomar(&gz, Metodo::Gzip, &pontos, de as u64, por_vez) == texto[de..]);
    }

    #[test]
    fn bytes_quaisquer_nunca_derrubam(mut gz in proptest::collection::vec(any::<u8>(), 0..3000)) {
        for m in [Metodo::Deflate, Metodo::Deflate64] {
            let _ = ler_tudo(&mut abrir(&gz, m));
        }
        gz.splice(0..0, [0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0]);
        let _ = descompactar(&gz);
    }

    #[test]
    fn um_byte_trocado_e_percebido(texto in conteudo(), onde in any::<Index>(), x in 1..=255u8) {
        let mut gz = comprimir(&texto);
        // Fora do cabeçalho, que tem data e sistema sem proteção
        let onde = 10 + onde.index(gz.len() - 10);
        gz[onde] ^= x;
        let mut f = abrir(&gz, Metodo::Gzip);
        let (lido, r) = ler_tudo(&mut f);
        prop_assert!(r.is_err() || f.dano().is_some() || lido == texto);
    }
}

#[test]
fn varios_membros_sao_um_texto_so() {
    let gz = [comprimir(b"um\n"), comprimir(b""), comprimir(b"dois\n")].concat();
    let (texto, r) = descompactar(&gz);
    r.unwrap();
    assert_eq!(texto, b"um\ndois\n");
}

#[test]
fn cortado_entrega_o_que_veio_antes() {
    let texto = "uma linha de log\n".repeat(50).into_bytes();
    let gz = comprimir(&texto);
    for n in 0..gz.len() {
        let (lido, r) = descompactar(&gz[..n]);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::UnexpectedEof, "{n}");
        assert!(texto.starts_with(&lido), "{n}");
    }
}

#[test]
fn zeros_no_fim_sao_ignorados_e_lixo_e_avisado() {
    let gz = comprimir(b"texto\n");
    for (resto, dano) in [(&[0u8; 5000][..], false), (b"outra coisa", true)] {
        let mut f = abrir(&[&gz, resto].concat(), Metodo::Gzip);
        let (texto, r) = ler_tudo(&mut f);
        r.unwrap();
        assert_eq!(texto, b"texto\n");
        assert_eq!(f.dano().is_some(), dano);
    }
}

#[test]
fn conferencia_errada_avisa_mas_mostra_tudo() {
    let mut gz = comprimir(b"primeiro\n");
    let n = gz.len();
    gz[n - 8] ^= 1;
    gz.extend(comprimir(b"segundo\n"));
    let mut f = abrir(&gz, Metodo::Gzip);
    let (texto, r) = ler_tudo(&mut f);
    r.unwrap();
    assert_eq!(texto, b"primeiro\nsegundo\n");
    assert!(f.dano().is_some());
}

#[test]
fn cabecalho_com_campos_opcionais() {
    let mut gz = vec![0x1F, 0x8B, 8, 0b1_1110, 0, 0, 0, 0, 0, 0];
    gz.extend([3, 0, 1, 2, 3]); // extra
    gz.extend(b"../../nome\0comentario\0");
    gz.extend([0, 0]); // conferência do cabeçalho
    gz.extend(&comprimir(b"texto\n")[10..]);
    let (texto, r) = descompactar(&gz);
    r.unwrap();
    assert_eq!(texto, b"texto\n");
}

#[test]
fn nome_sem_fim_no_cabecalho_e_recusado() {
    let mut gz = vec![0x1F, 0x8B, 8, 8, 0, 0, 0, 0, 0, 0];
    gz.resize(10 << 20, b'a');
    let (_, r) = descompactar(&gz);
    assert_eq!(r.unwrap_err().kind(), io::ErrorKind::InvalidData);
}

/// Um único bloco com código fixo, que repete `a` por muitos MB sem nenhuma fronteira.
fn bloco_gigante(repeticoes: usize) -> Vec<u8> {
    let (mut bytes, mut acumulado, mut n) = (Vec::new(), 0u32, 0);
    let mut por = |valor: u32, bits: u32, invertido: bool| {
        for i in 0..bits {
            let i = if invertido { bits - 1 - i } else { i };
            acumulado |= (valor >> i & 1) << n;
            n += 1;
            if n == 8 {
                bytes.push(acumulado as u8);
                (acumulado, n) = (0, 0);
            }
        }
    };
    por(0b011, 3, false); // último bloco, código fixo
    por(0x30 + u32::from(b'a'), 8, true);
    for _ in 0..repeticoes {
        por(0b1100_0101, 8, true); // tamanho 258
        por(0, 5, true); // distância 1
    }
    por(0, 7, true);
    por(0, 7, false); // completa o último byte
    bytes
}

#[test]
fn bloco_sem_fronteira_ainda_tem_pontos() {
    let dados = bloco_gigante(20_000);
    let total = 1 + 20_000 * 258;
    let (texto, pontos) = passar(&dados, Metodo::Deflate, 256 << 10, usize::MAX);
    assert_eq!(texto.len(), total);
    assert!(pontos.quantos() > 5, "{}", pontos.quantos());
    let de = total as u64 - 1000;
    let resto = retomar(&dados, Metodo::Deflate, &pontos, de, 100);
    assert!(resto.len() == 1000 && resto.iter().all(|b| *b == b'a'));
}

#[test]
fn deflate64_retoma_de_qualquer_ponto() {
    // Repetições a mais de 32 KB só existem no Deflate64
    let mut x = 1u32;
    let base: Vec<u8> = std::iter::repeat_with(|| {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (x >> 16) as u8
    })
    .take(40_000)
    .collect();
    let texto = base.repeat(20);
    let dados = include_bytes!("../../../testes/deflate64.bin");
    let (lido, pontos) = passar(dados, Metodo::Deflate64, 64 << 10, usize::MAX);
    assert!(lido == texto, "{} de {}", lido.len(), texto.len());
    assert!(pontos.quantos() > 5);
    for de in (0..=texto.len()).step_by(77_777) {
        let resto = retomar(dados, Metodo::Deflate64, &pontos, de as u64, 1000);
        assert!(resto == texto[de..], "{de}");
    }
    let (lido, r) = ler_tudo(&mut abrir(&dados[..dados.len() / 2], Metodo::Deflate64));
    assert_eq!(r.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    assert!(texto.starts_with(&lido) && !lido.is_empty());
}

#[test]
fn tamanho_e_conferencia_do_zip() {
    let gz = comprimir(b"texto\n");
    let cru = &gz[10..gz.len() - 8];
    let crc = crc32fast::hash(b"texto\n");
    for (esperado, dano) in [((crc, 6), false), ((crc ^ 1, 6), true), ((crc, 7), true)] {
        let f = Fluxo::novo(fonte(cru, 1), 0..cru.len() as u64, Metodo::Deflate);
        let mut f = f.conferindo(Some(esperado));
        let (texto, r) = ler_tudo(&mut f);
        r.unwrap();
        assert_eq!(texto, b"texto\n");
        assert_eq!(f.dano().is_some(), dano, "{esperado:?}");
    }
}

#[test]
fn os_pontos_respeitam_o_limite() {
    let gz = comprimir(&"uma linha de log bem comum\n".repeat(400_000).into_bytes());
    let mut pontos = Pontos::com_passo(&(0..gz.len() as u64), 100 << 10, 64 << 10, u64::MAX);
    let mut f = Fluxo::novo(fonte(&gz, usize::MAX), 0..gz.len() as u64, Metodo::Gzip);
    while f.proximo(pontos.quer(&f)).unwrap() {
        pontos.aproveitar(&f);
        assert!(pontos.bytes() <= 100 << 10);
    }
    // Depois de desbastar, o começo continua alcançável
    assert_eq!(pontos.antes_de(1000).fora, 0);
    assert!(pontos.quantos() > 3);
    let resto = retomar(&gz, Metodo::Gzip, &pontos, 5_000_000, usize::MAX);
    assert_eq!(resto.len(), 400_000 * 27 - 5_000_000);
}
