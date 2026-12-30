//! Entrega os pontos ao Windows, pela GDI.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, GetUpdateRect, RGBQUAD, ReleaseDC,
    SetDIBitsToDevice,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_REMOTESESSION, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos, WM_PAINT,
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use super::pintor::Area;

/// Se a janela está sendo vista por Área de Trabalho Remota.
pub fn sessao_remota() -> bool {
    // SAFETY: só lê uma configuração do Windows.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

/// O Windows só repinta a barra de título com o tema novo quando a moldura muda.
pub fn refazer_moldura(janela: &Window) {
    if let Ok(h) = janela.window_handle()
        && let RawWindowHandle::Win32(h) = h.as_raw()
    {
        let so_a_moldura =
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let hwnd = h.hwnd.get() as HWND;
        // SAFETY: a janela existe enquanto `janela` existir.
        unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, so_a_moldura) };
    }
}

/// Alguma parte da janela precisa ser desenhada de novo.
static PERDEU: AtomicBool = AtomicBool::new(false);

/// O Windows junta os pedidos dele aos nossos, e o `winit` às vezes responde antes de avisar.
/// Quem olha a mensagem primeiro sabe se uma parte da janela se perdeu.
pub fn vigiar_perdas(janela: &Window) {
    if let Ok(h) = janela.window_handle()
        && let RawWindowHandle::Win32(h) = h.as_raw()
    {
        // SAFETY: a janela é desta thread, e a função existe enquanto o programa existir.
        unsafe { SetWindowSubclass(h.hwnd.get() as HWND, Some(antes_do_winit), 1, 0) };
    }
}

unsafe extern "system" fn antes_do_winit(
    hwnd: HWND,
    mensagem: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: os argumentos são os que o Windows passou, e a região pode não ser pedida.
    unsafe {
        if mensagem == WM_PAINT && GetUpdateRect(hwnd, std::ptr::null_mut(), 0) != 0 {
            PERDEU.store(true, Ordering::Relaxed);
        }
        DefSubclassProc(hwnd, mensagem, w, l)
    }
}

/// Se algo se perdeu desde a última pergunta.
pub fn perdeu() -> bool {
    PERDEU.swap(false, Ordering::Relaxed)
}

/// `pontos` tem linhas de `largura`, de cima para baixo.
pub fn mostrar(janela: &Window, pontos: &[u32], largura: usize, areas: &[Area]) -> io::Result<()> {
    if areas.is_empty() {
        return Ok(());
    }
    let RawWindowHandle::Win32(h) = janela.window_handle().map_err(io::Error::other)?.as_raw()
    else {
        return Err(io::Error::other("a janela não é do Windows"));
    };
    let hwnd = h.hwnd.get() as HWND;
    // SAFETY: a janela existe enquanto `janela` existir, e o contexto é devolvido abaixo.
    let dc = unsafe { GetDC(hwnd) };
    if dc.is_null() {
        return Err(io::Error::other("o Windows não deu acesso à janela"));
    }
    let mut resultado = Ok(());
    for a in areas {
        let trecho = &pontos[a.y * largura..(a.y + a.altura) * largura];
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: largura as i32,
                // Negativa: de cima para baixo.
                biHeight: -(a.altura as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }],
        };
        // SAFETY: `trecho` tem `altura` linhas de `largura` pontos de 32 bits, como `info` diz.
        let linhas = unsafe {
            SetDIBitsToDevice(
                dc,
                a.x as i32,
                a.y as i32,
                a.largura as u32,
                a.altura as u32,
                a.x as i32,
                0,
                0,
                a.altura as u32,
                trecho.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
            )
        };
        if linhas == 0 {
            resultado = Err(io::Error::other("o Windows recusou a imagem"));
        }
    }
    // SAFETY: `dc` veio de `GetDC` com esta janela.
    unsafe { ReleaseDC(hwnd, dc) };
    resultado
}
