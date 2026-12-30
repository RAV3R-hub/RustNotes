//! Logs inventados, no formato do agente, para os testes.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use proptest::prelude::*;

use crate::cabecalho::{calendario, dias};
use crate::encoding::TextEncoding;
use crate::source::ByteSource;

/// 2026-01-02 00:00.
pub(crate) fn inicio() -> i64 {
    dias(2026, 1, 2).unwrap() * 86_400_000
}

/// Uma linha com data, sem a quebra. `n` escolhe o PID, a thread e a sessão.
pub(crate) fn linha(instante: i64, n: u32, texto: &str) -> String {
    let (ano, mes, dia) = calendario(instante.div_euclid(86_400_000));
    let ms = instante.rem_euclid(86_400_000);
    let (h, m) = (ms / 3_600_000, ms / 60_000 % 60);
    format!(
        "{ano:04}-{mes:02}-{dia:02}T{h:02}:{m:02}:{:02}.{:03}-0300 {:06} {} 4 AS-{} ROOT:a:01 CONN {texto}",
        ms / 1000 % 60,
        ms % 1000,
        100 + n % 3,
        2000 + n % 5,
        n % 4,
    )
}

pub(crate) fn codificar(texto: &str, enc: TextEncoding) -> Vec<u8> {
    match enc {
        TextEncoding::Utf8 => texto.as_bytes().to_vec(),
        // Só usamos caracteres que têm o mesmo número nas duas codificações.
        TextEncoding::Windows1252 => texto.chars().map(|c| c as u8).collect(),
        TextEncoding::Utf16Le => texto.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        TextEncoding::Utf16Be => texto.encode_utf16().flat_map(u16::to_be_bytes).collect(),
    }
}

pub(crate) fn codificacao() -> impl Strategy<Value = TextEncoding> {
    prop::sample::select(vec![
        TextEncoding::Utf8,
        TextEncoding::Windows1252,
        TextEncoding::Utf16Le,
        TextEncoding::Utf16Be,
    ])
}

/// Um log em ordem, com inversões de até 2 s, datas repetidas e linhas sem cabeçalho.
///
/// `ate` é o maior avanço de uma linha para a seguinte, em milissegundos.
pub(crate) fn em_ordem(linhas: usize, ate: i64) -> impl Strategy<Value = String> {
    let avanco = prop_oneof![2 => Just(0i64), 6 => 0..ate, 1 => 0..20 * ate];
    let depois = prop_oneof![
        8 => Just(String::new()),
        2 => "( em ação-[0-9]\\.p\r?\n){1,4}",
        1 => (1usize..1500).prop_map(|n| " sem cabeçalho\n".repeat(n)),
        1 => (1usize..90_000).prop_map(|n| "z".repeat(n) + "\n"),
        1 => Just("2026-13-45T99:00:00 não é data\n\n".to_owned()),
    ];
    let um = (avanco, 0i64..=2000, any::<u32>(), "[a-zç ]{0,30}", depois);
    let comeco = prop_oneof![Just(String::new()), Just("sem data\n\n".to_owned())];
    (comeco, prop::collection::vec(um, 1..linhas)).prop_map(|(mut saida, linhas)| {
        let mut agora = inicio();
        for (avanco, atraso, n, texto, depois) in linhas {
            agora += avanco;
            saida += &linha(agora - atraso, n, &texto);
            saida += if n % 2 == 0 { "\r\n" } else { "\n" };
            saida += &depois;
        }
        saida
    })
}

/// Linhas de 100 bytes, sem ocupar memória. `tempo` diz os milissegundos de cada uma desde
/// `inicio`; `None` é uma linha sem data. Conta os bytes lidos.
pub(crate) struct Fabricado {
    pub linhas: AtomicU64,
    pub tempo: fn(u64) -> Option<i64>,
    pub lidos: AtomicU64,
}

impl Fabricado {
    pub fn novo(linhas: u64, tempo: fn(u64) -> Option<i64>) -> Arc<Self> {
        Arc::new(Self {
            linhas: linhas.into(),
            tempo,
            lidos: AtomicU64::new(0),
        })
    }

    pub fn ler_lidos(&self) -> u64 {
        self.lidos.load(Ordering::Relaxed)
    }
}

impl ByteSource for Fabricado {
    fn len(&self) -> io::Result<u64> {
        Ok(self.linhas.load(Ordering::Relaxed) * 100)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let falta = self.len()?.saturating_sub(offset);
        let total = (buf.len() as u64).min(falta) as usize;
        self.lidos.fetch_add(total as u64, Ordering::Relaxed);
        let mut n = 0;
        while n < total {
            let p = offset + n as u64;
            let i = p / 100;
            let l = match (self.tempo)(i) {
                Some(t) => linha(inicio() + t, i as u32, &format!("n{i}")),
                None => format!("  em n{i}"),
            };
            let l = format!("{l:<99}\n");
            let parte = &l.as_bytes()[(p % 100) as usize..];
            let k = parte.len().min(total - n);
            buf[n..n + k].copy_from_slice(&parte[..k]);
            n += k;
        }
        Ok(n)
    }
}
