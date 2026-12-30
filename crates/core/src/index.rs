//! Índice esparso de linhas e sua criação em segundo plano.

use crate::encoding::{TextEncoding, newline_ends};

const LINHAS_POR_MARCA: u64 = 1024;
const BYTES_POR_MARCA: u64 = 1 << 20;
/// Sem este mínimo, um arquivo só de linhas vazias teria marcas demais.
const DISTANCIA_MINIMA: u64 = 64 << 10;
const MARCAS_POR_PAGINA: usize = 1024;
/// 8 MB. Acima disso, metade das marcas é descartada e a distância entre elas dobra.
const LIMITE_DE_MARCAS: usize = 512 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub offset: u64,
    /// Quebras de linha antes de `offset`.
    pub line: u64,
}

pub struct LineIndex {
    enc: TextEncoding,
    /// Páginas de tamanho fixo: crescer não exige copiar o índice inteiro.
    paginas: Vec<Vec<Checkpoint>>,
    marcas: usize,
    limite: usize,
    /// Quanto a distância entre marcas já aumentou: 1, 2, 4...
    escala: u64,
    ultima: Checkpoint,
    pos: u64,
    quebras: u64,
    fim_da_ultima_quebra: u64,
    /// Primeira metade de um caractere UTF-16 cortado entre dois trechos.
    pendente: Option<u8>,
    terminado: bool,
}

impl LineIndex {
    /// `start` é o tamanho do BOM.
    pub fn new(start: u64, enc: TextEncoding) -> Self {
        Self::com_limite(start, enc, LIMITE_DE_MARCAS)
    }

    fn com_limite(start: u64, enc: TextEncoding, limite: usize) -> Self {
        let inicio = Checkpoint {
            offset: start,
            line: 0,
        };
        let mut indice = Self {
            enc,
            paginas: Vec::new(),
            marcas: 0,
            limite,
            escala: 1,
            ultima: inicio,
            pos: start,
            quebras: 0,
            fim_da_ultima_quebra: start,
            pendente: None,
            terminado: false,
        };
        indice.marcar(inicio);
        indice
    }

    /// Recebe trechos consecutivos do arquivo.
    pub fn feed(&mut self, chunk: &[u8]) {
        if !self.enc.is_utf16() {
            return self.processar(chunk);
        }
        let mut resto = chunk;
        if let (Some(a), Some((b, cauda))) = (self.pendente, resto.split_first()) {
            self.pendente = None;
            self.processar(&[a, *b]);
            resto = cauda;
        }
        let inteiros = resto.len() / 2 * 2;
        self.processar(&resto[..inteiros]);
        if let Some(b) = resto.get(inteiros) {
            self.pendente = Some(*b);
        }
    }

    fn processar(&mut self, chunk: &[u8]) {
        for fim in newline_ends(chunk, self.pos, self.enc) {
            self.marcar_por_tamanho(fim - 1);
            self.quebras += 1;
            self.fim_da_ultima_quebra = fim;
            let distancia = fim - self.ultima.offset;
            let linhas = self.quebras - self.ultima.line;
            if distancia >= BYTES_POR_MARCA * self.escala
                || (linhas >= LINHAS_POR_MARCA * self.escala
                    && distancia >= DISTANCIA_MINIMA * self.escala)
            {
                self.marcar(Checkpoint {
                    offset: fim,
                    line: self.quebras,
                });
            }
        }
        self.pos += chunk.len() as u64;
        self.marcar_por_tamanho(self.pos);
    }

    /// Cria as marcas por tamanho até `limite`, inclusive.
    fn marcar_por_tamanho(&mut self, limite: u64) {
        while self.ultima.offset + BYTES_POR_MARCA * self.escala <= limite {
            self.marcar(Checkpoint {
                offset: self.ultima.offset + BYTES_POR_MARCA * self.escala,
                line: self.quebras,
            });
        }
    }

    fn marcar(&mut self, marca: Checkpoint) {
        if self.marcas >= self.limite {
            self.reduzir();
        }
        self.marcas += 1;
        self.ultima = marca;
        match self.paginas.last_mut() {
            Some(p) if p.len() < MARCAS_POR_PAGINA => p.push(marca),
            _ => {
                let mut p = Vec::with_capacity(MARCAS_POR_PAGINA);
                p.push(marca);
                self.paginas.push(p);
            }
        }
    }

    /// Descarta uma marca sim, outra não, sem copiar o índice.
    fn reduzir(&mut self) {
        self.marcas = self.marcas.div_ceil(2);
        for i in 0..self.marcas {
            let marca = self.paginas[2 * i / MARCAS_POR_PAGINA][2 * i % MARCAS_POR_PAGINA];
            self.paginas[i / MARCAS_POR_PAGINA][i % MARCAS_POR_PAGINA] = marca;
        }
        self.paginas
            .truncate(self.marcas.div_ceil(MARCAS_POR_PAGINA));
        let resto = (self.marcas - 1) % MARCAS_POR_PAGINA + 1;
        if let Some(p) = self.paginas.last_mut() {
            p.truncate(resto);
        }
        self.escala *= 2;
    }

    pub fn finish(&mut self) {
        self.terminado = true;
    }

    /// Permite continuar depois de `finish` ou de uma pausa. O próximo trecho deve começar em
    /// `indexed_to()`: metade de um caractere UTF-16 é lida de novo.
    pub fn reopen(&mut self) {
        self.terminado = false;
        self.pendente = None;
    }

    pub fn is_finished(&self) -> bool {
        self.terminado
    }

    pub fn indexed_to(&self) -> u64 {
        // No fim, um byte que sobrou conta como lido.
        self.pos + u64::from(self.terminado && self.pendente.is_some())
    }

    /// "a\nb\n" e "a\nb" têm 2 linhas; arquivo vazio tem 0.
    pub fn line_count(&self) -> u64 {
        self.quebras + u64::from(self.indexed_to() > self.fim_da_ultima_quebra)
    }

    /// Última marca com `marca.line < line`; para 0, o início.
    pub fn before_line(&self, line: u64) -> Checkpoint {
        self.ultima_que(|m| m.line < line)
    }

    /// Última marca com `marca.offset <= offset`.
    pub fn before_offset(&self, offset: u64) -> Checkpoint {
        self.ultima_que(|m| m.offset <= offset)
    }

    fn ultima_que(&self, vale: impl Fn(&Checkpoint) -> bool) -> Checkpoint {
        let n = self.paginas.partition_point(|p| vale(&p[0]));
        let pagina = &self.paginas[n.saturating_sub(1)];
        pagina[pagina.partition_point(&vale).saturating_sub(1)]
    }

    pub fn memory_bytes(&self) -> usize {
        let marcas: usize = self.paginas.iter().map(Vec::capacity).sum();
        marcas * size_of::<Checkpoint>() + self.paginas.capacity() * size_of::<Vec<Checkpoint>>()
    }

    #[cfg(test)]
    fn marcas(&self) -> impl Iterator<Item = Checkpoint> {
        self.paginas.iter().flatten().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn conta_linhas() {
        for (t, n) in [("", 0), ("a", 1), ("a\nb", 2), ("a\nb\n", 2), ("\n\n", 2)] {
            let mut i = LineIndex::new(0, TextEncoding::Utf8);
            i.feed(t.as_bytes());
            i.finish();
            assert_eq!(i.line_count(), n, "{t:?}");
        }
    }

    #[test]
    fn linhas_vazias_nao_inflam_o_indice() {
        let mut i = LineIndex::new(0, TextEncoding::Utf8);
        for _ in 0..64 {
            i.feed(&vec![b'\n'; 1 << 20]);
        }
        // 64 MB / 64 KB = 1.024 marcas de 16 bytes, mais folga
        assert!(i.memory_bytes() <= 64 * 1024, "{}", i.memory_bytes());
    }

    #[test]
    fn linha_gigante_recebe_marcas_a_cada_mb() {
        let mut i = LineIndex::new(0, TextEncoding::Utf8);
        i.feed(&vec![b'x'; 5 << 20]);
        assert_eq!(
            i.before_offset(3 << 20),
            Checkpoint {
                offset: 3 << 20,
                line: 0
            }
        );
    }

    #[test]
    fn marca_a_cada_1024_linhas_e_busca_nos_dois_sentidos() {
        let mut i = LineIndex::new(0, TextEncoding::Utf8);
        // 100 bytes por linha: 1.024 linhas ocupam 102.400 bytes, acima do mínimo
        let linha = [b"x".repeat(99), b"\n".to_vec()].concat();
        i.feed(&linha.repeat(3000));
        i.finish();
        let marca = |n: u64| Checkpoint {
            offset: n * 102_400,
            line: n * 1024,
        };
        assert_eq!(i.before_offset(102_399), marca(0));
        assert_eq!(i.before_offset(102_400), marca(1));
        assert_eq!(i.before_offset(u64::MAX), marca(2));
        assert_eq!(i.before_line(0), marca(0));
        assert_eq!(i.before_line(1024), marca(0)); // só marcas com line < 1024
        assert_eq!(i.before_line(1025), marca(1));
        assert_eq!(i.indexed_to(), 300_000);
        assert!(i.is_finished());
    }

    #[test]
    fn utf16_dividido_no_meio_de_um_caractere() {
        let mut i = LineIndex::new(2, TextEncoding::Utf16Le);
        i.feed(b"a\0\n");
        i.feed(b"\0b\0");
        i.finish();
        assert_eq!(i.line_count(), 2);
        assert_eq!(i.indexed_to(), 8);
    }

    fn retrato(i: &LineIndex) -> (Vec<Checkpoint>, u64, u64) {
        (i.marcas().collect(), i.line_count(), i.indexed_to())
    }

    fn conteudo() -> impl Strategy<Value = Vec<u8>> {
        // Repetições passam dos limites de 64 KB e 1 MB sem gerar entradas enormes
        let pedaco = (
            prop::collection::vec(prop_oneof![Just(b'\n'), Just(0u8), any::<u8>()], 1..40),
            1usize..12_000,
        );
        prop::collection::vec(pedaco, 0..8)
            .prop_map(|v| v.into_iter().flat_map(|(p, n)| p.repeat(n)).collect())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn trechos_nao_mudam_o_resultado(
            dados in conteudo(),
            cortes in prop::collection::vec(any::<prop::sample::Index>(), 0..20),
            enc in prop::sample::select(vec![
                TextEncoding::Utf8, TextEncoding::Utf16Le, TextEncoding::Utf16Be,
            ]),
        ) {
            let mut inteiro = LineIndex::new(0, enc);
            inteiro.feed(&dados);
            inteiro.finish();

            let mut pontos: Vec<usize> = cortes.iter().map(|c| c.index(dados.len() + 1)).collect();
            pontos.extend([0, dados.len()]);
            pontos.sort_unstable();
            let mut partes = LineIndex::new(0, enc);
            for w in pontos.windows(2) {
                partes.feed(&dados[w[0]..w[1]]);
            }
            partes.finish();
            prop_assert_eq!(retrato(&inteiro), retrato(&partes));

            // Confere com uma contagem direta
            let quebras: Vec<u64> = newline_ends(&dados, 0, enc).collect();
            for m in inteiro.marcas() {
                let antes = quebras.iter().filter(|q| **q <= m.offset).count() as u64;
                prop_assert_eq!(m.line, antes);
            }
        }
    }

    #[test]
    fn continuar_equivale_a_indexar_de_uma_vez() {
        let mut i = LineIndex::new(0, TextEncoding::Utf8);
        i.feed(b"um\ndo");
        i.finish();
        assert_eq!(i.line_count(), 2);
        i.reopen();
        i.feed(b"is\ntres\n");
        i.finish();
        assert_eq!((i.line_count(), i.indexed_to()), (3, 13));
    }

    #[test]
    fn utf16_continua_com_byte_pendente() {
        let texto: Vec<u8> = "a\nção\nb\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut inteiro = LineIndex::new(0, TextEncoding::Utf16Le);
        inteiro.feed(&texto);
        inteiro.finish();
        for corte in 0..=texto.len() {
            for terminar in [true, false] {
                let mut i = LineIndex::new(0, TextEncoding::Utf16Le);
                i.feed(&texto[..corte]);
                if terminar {
                    i.finish();
                }
                i.reopen();
                // Quem continua lê de novo a partir de `indexed_to`
                i.feed(&texto[i.indexed_to() as usize..]);
                i.finish();
                assert_eq!(retrato(&i), retrato(&inteiro), "{corte} {terminar}");
            }
        }
    }

    #[test]
    fn marcas_tem_limite() {
        let mut i = LineIndex::com_limite(0, TextEncoding::Utf8, 2048);
        let linha = [b"x".repeat(99), b"\n".to_vec()].concat();
        let trecho = linha.repeat(10_240);
        let trechos = 600;
        for _ in 0..trechos {
            i.feed(&trecho);
            assert!(i.marcas().count() <= 2048);
        }
        i.finish();
        assert_eq!(i.line_count(), trechos * 10_240);
        assert!(i.marcas().count() >= 1024);
        for m in i.marcas() {
            assert_eq!(m.offset, m.line * 100);
        }
        for linha in [0, 1, 5000, 1_000_000, trechos * 10_240 - 1] {
            let m = i.before_line(linha);
            assert!(m.line < linha || linha == 0);
            assert!(linha - m.line <= 16 * 1024, "{linha} {m:?}");
            let m = i.before_offset(linha * 100 + 50);
            assert!(m.offset <= linha * 100 + 50);
            assert!(linha * 100 - m.offset <= 16 * 102_400, "{linha} {m:?}");
        }
    }
}
