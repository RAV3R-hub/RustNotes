//! Um trecho de outra fonte, visto como um arquivo inteiro.

use std::io;
use std::ops::Range;
use std::sync::Arc;

use crate::source::ByteSource;

/// Um arquivo guardado sem compressão dentro de um pacote.
pub(crate) struct Recorte {
    pub base: Arc<dyn ByteSource>,
    pub faixa: Range<u64>,
}

impl ByteSource for Recorte {
    fn len(&self) -> io::Result<u64> {
        let fim = self.faixa.end.min(self.base.len()?);
        Ok(fim.saturating_sub(self.faixa.start))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let tamanho = self.faixa.end.saturating_sub(self.faixa.start);
        let falta = tamanho.saturating_sub(offset);
        let n = usize::try_from(falta).unwrap_or(usize::MAX).min(buf.len());
        if n == 0 {
            return Ok(0);
        }
        self.base.read_at(self.faixa.start + offset, &mut buf[..n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemSource;

    #[test]
    fn so_mostra_a_faixa() {
        let base: Arc<dyn ByteSource> = Arc::new(MemSource(b"0123456789".to_vec()));
        // (faixa, conteúdo): a faixa declarada pode passar do fim do arquivo
        for (faixa, esperado) in [(2..5, "234"), (8..99, "89"), (4..4, ""), (50..60, "")] {
            let r = Recorte {
                base: base.clone(),
                faixa,
            };
            assert_eq!(r.len().unwrap(), esperado.len() as u64);
            let mut buf = [0; 20];
            let n = r.read_at(0, &mut buf).unwrap();
            assert_eq!(&buf[..n], esperado.as_bytes());
            assert_eq!(r.read_at(1, &mut buf).unwrap(), n.saturating_sub(1));
            assert_eq!(r.read_at(u64::MAX, &mut buf).unwrap(), 0);
        }
    }
}
