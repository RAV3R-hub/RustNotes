//! Cache LRU de blocos, com limite de memória.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::source::ByteSource;

/// Por quanto tempo valem o tamanho e o fim do arquivo, que podem mudar.
const VALIDADE: Duration = Duration::from_secs(1);

struct Bloco {
    dados: Arc<[u8]>,
    ultimo_uso: u64,
    /// Só no bloco do fim, que ainda pode crescer.
    vence: Option<Instant>,
}

#[derive(Default)]
struct Estado {
    blocos: HashMap<u64, Bloco>,
    relogio: u64,
    tamanho: Option<u64>,
    tamanho_vence: Option<Instant>,
}

pub struct BlockCache {
    source: Arc<dyn ByteSource>,
    block_size: usize,
    max_blocos: usize,
    /// Um limite menor, enquanto ninguém vê o texto.
    encolhido: AtomicUsize,
    /// Bytes em uso fora daqui, que saem do limite deste cache.
    emprestados: Option<&'static AtomicUsize>,
    validade: Duration,
    estado: Mutex<Estado>,
}

impl BlockCache {
    pub fn new(source: Arc<dyn ByteSource>, block_size: usize, max_bytes: usize) -> Self {
        assert!(block_size > 0, "o bloco precisa ter tamanho");
        Self {
            source,
            block_size,
            max_blocos: max_bytes / block_size,
            encolhido: AtomicUsize::new(usize::MAX),
            emprestados: None,
            validade: VALIDADE,
            estado: Mutex::default(),
        }
    }

    /// Devolve até `len` bytes; menos somente no fim do arquivo.
    pub fn read(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let tamanho = self.block_size as u64;
        let mut saida = Vec::with_capacity(len);
        while saida.len() < len {
            let pos = offset + saida.len() as u64;
            let inicio = (pos % tamanho) as usize;
            let bloco = self.bloco(pos / tamanho, inicio + len - saida.len())?;
            if inicio >= bloco.len() {
                break;
            }
            let fim = bloco.len().min(inicio + len - saida.len());
            saida.extend_from_slice(&bloco[inicio..fim]);
        }
        Ok(saida)
    }

    /// Muda por quanto tempo valem o tamanho e o fim do arquivo.
    pub fn valer_por(&mut self, validade: Duration) {
        self.validade = validade;
    }

    pub fn tamanho_conhecido(&self) -> Option<u64> {
        self.estado().tamanho
    }

    /// Informa o tamanho que acaba de ser visto no disco. Se diminuiu, o fim guardado não vale
    /// mais; se cresceu, falta só o que chegou depois.
    pub fn lembrar_tamanho(&self, tamanho: u64) {
        let mut e = self.estado();
        if e.tamanho.is_none_or(|t| t > tamanho) {
            e.blocos.retain(|_, b| b.vence.is_none());
        }
        e.tamanho = Some(tamanho);
        e.tamanho_vence = Instant::now().checked_add(self.validade);
    }

    /// Copia para `buf` o que já está guardado, sem ler nada nem mudar a ordem de descarte.
    pub(crate) fn espiar(&self, offset: u64, buf: &mut [u8]) -> Option<usize> {
        let tamanho = self.block_size as u64;
        let dados = self.estado().blocos.get(&(offset / tamanho))?.dados.clone();
        let resto = dados.get((offset % tamanho) as usize..)?;
        let n = resto.len().min(buf.len());
        buf[..n].copy_from_slice(&resto[..n]);
        (n > 0).then_some(n)
    }

    /// O conteúdo mudou: nada do que está guardado vale mais.
    pub fn esvaziar(&self) {
        self.estado().blocos.clear();
    }

    /// Descarta os blocos usados há mais tempo, até sobrarem no máximo `bytes`.
    pub(crate) fn reduzir(&self, bytes: usize) {
        let mut e = self.estado();
        let mut usos: Vec<u64> = e.blocos.values().map(|b| b.ultimo_uso).collect();
        usos.sort_unstable_by(|a, b| b.cmp(a));
        if let Some(ultimo) = usos.get(bytes / self.block_size) {
            e.blocos.retain(|_, b| b.ultimo_uso > *ultimo);
        }
    }

    /// Nos testes, só uma mudança percebida descarta o que está guardado.
    #[cfg(test)]
    pub(crate) fn nao_vencer(&mut self) {
        self.validade = Duration::from_secs(3600);
        *self.estado() = Estado::default();
    }

    pub(crate) fn emprestar_para(&mut self, usados: &'static AtomicUsize) {
        self.emprestados = Some(usados);
    }

    /// `None` volta ao limite normal.
    pub(crate) fn encolher(&self, bytes: Option<usize>) {
        let blocos = bytes.map_or(usize::MAX, |b| (b / self.block_size).max(1));
        if self.encolhido.swap(blocos, Ordering::Relaxed) != blocos
            && let Some(b) = bytes
        {
            self.reduzir(b);
        }
    }

    /// Ao menos metade do limite fica sempre para o cache.
    fn cabem(&self) -> usize {
        let fora = self.emprestados.map_or(0, |b| b.load(Ordering::Relaxed));
        let cabem = self.max_blocos - fora.div_ceil(self.block_size).min(self.max_blocos / 2);
        cabem.min(self.encolhido.load(Ordering::Relaxed))
    }

    pub fn cached_bytes(&self) -> usize {
        self.estado().blocos.len() * self.block_size
    }

    fn estado(&self) -> MutexGuard<'_, Estado> {
        self.estado.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// O bloco inteiro ou, no fim do arquivo, ao menos os primeiros `precisa` bytes, se existirem.
    fn bloco(&self, numero: u64, precisa: usize) -> io::Result<Arc<[u8]>> {
        let base = numero * self.block_size as u64;
        let mut buf = Vec::new();
        let mut vence_antes = None;
        {
            let mut e = self.estado();
            e.relogio += 1;
            let agora = e.relogio;
            let tamanho = e.tamanho;
            if let Some(b) = e.blocos.get_mut(&numero)
                && b.vence.is_none_or(|t| Instant::now() < t)
            {
                b.ultimo_uso = agora;
                let ate = base + b.dados.len() as u64;
                if b.vence.is_none() || b.dados.len() >= precisa || Some(ate) == tamanho {
                    return Ok(b.dados.clone());
                }
                // O arquivo cresceu: só falta o que chegou depois.
                buf = b.dados.to_vec();
                vence_antes = b.vence;
            }
        }
        // A leitura acontece sem segurar o cache.
        let mut lidos = buf.len();
        buf.resize(self.block_size, 0);
        while lidos < buf.len() {
            match self
                .source
                .read_at(base + lidos as u64, &mut buf[lidos..])?
            {
                0 => break,
                n => lidos += n,
            }
        }
        buf.truncate(lidos);
        let dados: Arc<[u8]> = buf.into();
        if self.max_blocos > 0 {
            // O último bloco pode crescer, por isso vale por pouco tempo.
            let parcial = dados.len() < self.block_size;
            let vence =
                parcial.then(|| vence_antes.unwrap_or_else(|| Instant::now() + self.validade));
            let mut e = self.estado();
            e.blocos.remove(&numero);
            while e.blocos.len() >= self.cabem() {
                let antigo = e.blocos.iter().min_by_key(|(_, b)| b.ultimo_uso);
                let Some(antigo) = antigo.map(|(n, _)| *n) else {
                    break;
                };
                e.blocos.remove(&antigo);
            }
            let ultimo_uso = e.relogio;
            let dados = dados.clone();
            let bloco = Bloco {
                dados,
                ultimo_uso,
                vence,
            };
            e.blocos.insert(numero, bloco);
        }
        Ok(dados)
    }
}

impl ByteSource for BlockCache {
    fn len(&self) -> io::Result<u64> {
        {
            let e = self.estado();
            if let (Some(n), Some(t)) = (e.tamanho, e.tamanho_vence)
                && Instant::now() < t
            {
                return Ok(n);
            }
        }
        let n = self.source.len()?;
        self.lembrar_tamanho(n);
        Ok(n)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let tamanho = self.block_size as u64;
        let inicio = (offset % tamanho) as usize;
        let bloco = self.bloco(offset / tamanho, inicio + buf.len())?;
        let resto = bloco.get(inicio..).unwrap_or_default();
        let n = resto.len().min(buf.len());
        buf[..n].copy_from_slice(&resto[..n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn encolhe_e_volta_ao_limite() {
        let c = BlockCache::new(Arc::new(MemSource(vec![1; 1000])), 10, 100);
        c.read(0, 1000).unwrap();
        assert_eq!(c.cached_bytes(), 100);
        c.encolher(Some(30));
        assert_eq!(c.cached_bytes(), 30);
        c.read(0, 1000).unwrap();
        assert_eq!(c.cached_bytes(), 30);
        c.encolher(None);
        c.read(0, 1000).unwrap();
        assert_eq!(c.cached_bytes(), 100);
    }

    #[test]
    fn le_atravessando_blocos() {
        let c = BlockCache::new(Arc::new(MemSource(b"abcdefghij".to_vec())), 4, 8);
        assert_eq!(c.read(2, 6).unwrap(), b"cdefgh");
        assert_eq!(c.read(8, 10).unwrap(), b"ij");
        assert_eq!(c.read(50, 4).unwrap(), b"");
    }

    #[test]
    fn respeita_o_limite() {
        let c = BlockCache::new(Arc::new(MemSource(vec![1; 1000])), 10, 50);
        for i in 0..100 {
            c.read(i * 10, 10).unwrap();
        }
        assert!(c.cached_bytes() <= 50);
        assert!(c.cached_bytes() > 0);
    }

    /// Entrega no máximo 3 bytes por vez e conta as leituras.
    struct Picada(MemSource, AtomicUsize);
    impl ByteSource for Picada {
        fn len(&self) -> io::Result<u64> {
            self.0.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.1.fetch_add(1, Ordering::Relaxed);
            let n = buf.len().min(3);
            self.0.read_at(offset, &mut buf[..n])
        }
    }

    #[test]
    fn junta_leituras_parciais_e_reaproveita_blocos() {
        let fonte = Arc::new(Picada(MemSource((0..16).collect()), AtomicUsize::new(0)));
        let c = BlockCache::new(fonte.clone(), 8, 16);
        assert_eq!(c.read(0, 16).unwrap(), (0..16).collect::<Vec<u8>>());
        let antes = fonte.1.load(Ordering::Relaxed);
        c.read(3, 10).unwrap();
        assert_eq!(fonte.1.load(Ordering::Relaxed), antes);
    }

    #[test]
    fn descarta_o_menos_usado() {
        let fonte = Arc::new(Picada(MemSource(vec![7; 40]), AtomicUsize::new(0)));
        let c = BlockCache::new(fonte.clone(), 2, 4);
        c.read(0, 2).unwrap();
        c.read(2, 2).unwrap();
        c.read(0, 2).unwrap(); // o bloco 1 passa a ser o menos usado
        c.read(4, 2).unwrap();
        let antes = fonte.1.load(Ordering::Relaxed);
        c.read(0, 2).unwrap();
        assert_eq!(fonte.1.load(Ordering::Relaxed), antes);
    }

    /// Conteúdo que muda durante o teste; conta as leituras e as consultas de tamanho.
    #[derive(Default)]
    struct Mutavel(Mutex<Vec<u8>>, AtomicUsize, AtomicUsize);
    impl ByteSource for Mutavel {
        fn len(&self) -> io::Result<u64> {
            self.2.fetch_add(1, Ordering::Relaxed);
            Ok(self.0.lock().unwrap().len() as u64)
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.1.fetch_add(1, Ordering::Relaxed);
            MemSource(self.0.lock().unwrap().clone()).read_at(offset, buf)
        }
    }

    #[test]
    fn guarda_o_fim_e_o_tamanho() {
        let fonte = Arc::new(Mutavel::default());
        *fonte.0.lock().unwrap() = b"abcdef".to_vec();
        let mut c = BlockCache::new(fonte.clone(), 4, 16);
        c.nao_vencer();
        assert_eq!(c.len().unwrap(), 6);
        assert_eq!(c.read(4, 2).unwrap(), b"ef");
        let antes = fonte.1.load(Ordering::Relaxed);
        assert_eq!(c.read(4, 2).unwrap(), b"ef");
        assert_eq!(c.len().unwrap(), 6);
        assert_eq!(fonte.1.load(Ordering::Relaxed), antes);
        assert_eq!(fonte.2.load(Ordering::Relaxed), 1);

        // Depois de crescer, só o que chegou é lido.
        fonte.0.lock().unwrap().extend(b"gh");
        c.lembrar_tamanho(8);
        assert_eq!(c.read(0, 8).unwrap(), b"abcdefgh");
        assert_eq!(c.len().unwrap(), 8);
        assert_eq!(fonte.2.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn ao_crescer_le_so_o_que_chegou() {
        let fonte = Arc::new(Mutavel::default());
        *fonte.0.lock().unwrap() = b"abcdef".to_vec();
        let mut c = BlockCache::new(fonte.clone(), 100, 1000);
        c.nao_vencer();
        c.len().unwrap();
        c.read(0, 6).unwrap();
        // Se o começo fosse lido de novo, apareceria em maiúsculas.
        *fonte.0.lock().unwrap() = b"ABCDEFgh".to_vec();
        c.lembrar_tamanho(8);
        assert_eq!(c.read(0, 6).unwrap(), b"abcdef");
        assert_eq!(c.read(0, 8).unwrap(), b"abcdefgh");
        // Ao encolher, nada do fim vale.
        *fonte.0.lock().unwrap() = b"ABC".to_vec();
        c.lembrar_tamanho(3);
        assert_eq!(c.read(0, 8).unwrap(), b"ABC");
    }

    #[test]
    fn o_fim_e_o_tamanho_vencem() {
        let fonte = Arc::new(Mutavel::default());
        *fonte.0.lock().unwrap() = b"abcdef".to_vec();
        let mut c = BlockCache::new(fonte.clone(), 4, 16);
        c.validade = Duration::ZERO;
        assert_eq!(
            (c.read(4, 2).unwrap(), c.len().unwrap()),
            (b"ef".to_vec(), 6)
        );
        *fonte.0.lock().unwrap() = b"abcdEFG".to_vec();
        assert_eq!(
            (c.read(4, 2).unwrap(), c.len().unwrap()),
            (b"EF".to_vec(), 7)
        );
    }

    #[test]
    fn empresta_ate_metade_do_limite() {
        static FORA: AtomicUsize = AtomicUsize::new(0);
        let mut c = BlockCache::new(Arc::new(MemSource(vec![1; 1000])), 10, 100);
        c.emprestar_para(&FORA);
        for (fora, guardados) in [(0, 100), (25, 70), (1000, 50), (0, 100)] {
            FORA.store(fora, Ordering::Relaxed);
            c.read(0, 1000).unwrap();
            assert_eq!(c.cached_bytes(), guardados);
        }
    }

    #[test]
    fn reduzir_deixa_os_mais_recentes() {
        let c = BlockCache::new(Arc::new(MemSource(vec![7; 100])), 10, 100);
        for i in [0, 1, 2, 3, 1] {
            c.read(i * 10, 1).unwrap();
        }
        c.reduzir(1000);
        assert_eq!(c.cached_bytes(), 40);
        c.reduzir(25);
        assert_eq!(c.cached_bytes(), 20);
        let guardados: Vec<bool> = (0..4)
            .map(|i| c.espiar(i * 10, &mut [0]).is_some())
            .collect();
        assert_eq!(guardados, [false, true, false, true]);
    }
}
