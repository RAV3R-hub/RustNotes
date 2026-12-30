//! Texto para a área de transferência do Windows.
//!
//! O texto é escrito direto no bloco de memória que o Windows recebe. Passar por uma `String`
//! faria uma cópia no limite ocupar 48 MB, e não 32 MB.

use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalReAlloc, GlobalUnlock,
};

const CF_UNICODETEXT: u32 = 13;
/// Outro programa pode estar usando a área por um instante.
const TENTATIVAS: u32 = 20;
const ENTRE_TENTATIVAS: Duration = Duration::from_millis(10);

/// Bytes do último texto colocado. O Windows mantém o bloco neste programa até a próxima cópia, e
/// uma segunda cópia grande se somaria a ele.
pub(crate) static ENTREGUES: AtomicUsize = AtomicUsize::new(0);

/// Texto em UTF-16, com lugar para o NUL do fim.
pub struct Texto {
    memoria: HGLOBAL,
    capacidade: usize,
    unidades: usize,
}

// SAFETY: o bloco pertence só a este valor e pode ser usado e liberado por qualquer thread.
unsafe impl Send for Texto {}

impl Texto {
    /// Reserva de uma vez lugar para até `capacidade` unidades de UTF-16.
    pub(crate) fn com_capacidade(capacidade: usize) -> io::Result<Self> {
        let bytes = 2 * (capacidade + 1);
        // SAFETY: só reserva memória; a falha é conferida.
        let memoria = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) };
        if memoria.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            memoria,
            capacidade,
            unidades: 0,
        })
    }

    fn com_o_bloco<T>(&self, usar: impl FnOnce(*mut u16) -> T) -> io::Result<T> {
        // SAFETY: `memoria` é um bloco válido até `self` ser descartado.
        let inicio = unsafe { GlobalLock(self.memoria) };
        if inicio.is_null() {
            return Err(io::Error::last_os_error());
        }
        let r = usar(inicio.cast());
        // SAFETY: desfaz o `GlobalLock` acima.
        unsafe { GlobalUnlock(self.memoria) };
        Ok(r)
    }

    /// Falha, sem escrever nada, se não couber.
    pub(crate) fn acrescentar(&mut self, parte: &[u16]) -> io::Result<()> {
        if parte.len() > self.capacidade - self.unidades {
            return Err(io::Error::other("o texto passou do espaço reservado"));
        }
        let pos = self.unidades;
        // SAFETY: o bloco tem `capacidade + 1` unidades, e `pos + parte.len()` não passa disso.
        self.com_o_bloco(|b| unsafe {
            b.add(pos)
                .copy_from_nonoverlapping(parte.as_ptr(), parte.len());
        })?;
        self.unidades += parte.len();
        Ok(())
    }

    /// Escreve o NUL do fim e devolve ao Windows o que sobrou.
    pub(crate) fn terminar(&mut self) -> io::Result<()> {
        let (fim, sobra) = (self.unidades, self.capacidade - self.unidades);
        // SAFETY: de `fim` ao fim do bloco há `sobra + 1` unidades. O que sobra é zerado porque
        // outros programas podem ver o bloco inteiro.
        self.com_o_bloco(|b| unsafe { b.add(fim).write_bytes(0, sobra + 1) })?;
        // SAFETY: sem `GMEM_MOVEABLE`, o bloco só encolhe se puder continuar onde está.
        let menor = unsafe { GlobalReAlloc(self.memoria, 2 * (fim + 1), 0) };
        if !menor.is_null() {
            self.memoria = menor;
            self.capacidade = fim;
        }
        Ok(())
    }

    /// Em unidades de UTF-16.
    pub fn len(&self) -> usize {
        self.unidades
    }

    pub fn is_empty(&self) -> bool {
        self.unidades == 0
    }

    /// Troca o que está na área de transferência por este texto.
    pub fn colocar(mut self) -> io::Result<()> {
        let mut tentativa = 0;
        // SAFETY: sem janela dona, a área fica com o Windows depois de fechada.
        while unsafe { OpenClipboard(null_mut()) } == 0 {
            tentativa += 1;
            if tentativa == TENTATIVAS {
                return Err(io::Error::last_os_error());
            }
            std::thread::sleep(ENTRE_TENTATIVAS);
        }
        // SAFETY: a área está aberta por esta thread. Se `SetClipboardData` aceitar o bloco, ele
        // passa a ser do Windows e não pode mais ser liberado aqui.
        unsafe {
            let entregue =
                EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, self.memoria).is_null();
            let r = if entregue {
                self.memoria = null_mut();
                ENTREGUES.store(2 * (self.capacidade + 1), Ordering::Relaxed);
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            };
            CloseClipboard();
            r
        }
    }

    fn como_string(&self) -> String {
        let texto = self.com_o_bloco(|b| {
            // SAFETY: as primeiras `unidades` do bloco já foram escritas.
            let unidades = unsafe { std::slice::from_raw_parts(b, self.unidades) };
            String::from_utf16_lossy(unidades)
        });
        texto.unwrap_or_default()
    }
}

impl std::fmt::Display for Texto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.como_string())
    }
}

impl std::fmt::Debug for Texto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Texto({} unidades)", self.unidades)
    }
}

impl Drop for Texto {
    fn drop(&mut self) {
        if !self.memoria.is_null() {
            // SAFETY: o bloco ainda é deste valor.
            unsafe { GlobalFree(self.memoria) };
        }
    }
}

#[cfg(test)]
mod testes {
    use windows_sys::Win32::System::Memory::GlobalSize;

    use super::*;

    #[test]
    fn guarda_termina_e_encolhe() {
        for (capacidade, escrito) in [(0, ""), (3, "abc"), (100, "ação"), (1 << 20, "um\r\n")] {
            let mut t = Texto::com_capacidade(capacidade).unwrap();
            let unidades: Vec<u16> = escrito.encode_utf16().collect();
            for u in &unidades {
                t.acrescentar(&[*u]).unwrap();
            }
            t.terminar().unwrap();
            assert_eq!((t.len(), t.to_string().as_str()), (unidades.len(), escrito));
            // SAFETY: o bloco é válido.
            let tamanho = unsafe { GlobalSize(t.memoria) } / 2;
            let todo =
                t.com_o_bloco(|b| unsafe { std::slice::from_raw_parts(b, tamanho).to_vec() });
            assert!(todo.unwrap()[unidades.len()..].iter().all(|u| *u == 0));
            assert!(tamanho <= unidades.len() + 1 + 2048, "sobrou {tamanho}");
        }
    }

    #[test]
    fn nao_escreve_alem_do_reservado() {
        let mut t = Texto::com_capacidade(2).unwrap();
        t.acrescentar(&[1]).unwrap();
        assert!(t.acrescentar(&[2, 3]).is_err());
        assert_eq!(t.len(), 1);
    }
}
