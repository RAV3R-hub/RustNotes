//! O ícone da janela e do Sobre é o mesmo do executável, que vem de `arte/icone.ico`.

use std::ptr::null;

use eframe::egui::ColorImage;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON,
    SM_CXSMICON, SendMessageW, WM_SETICON,
};

/// O número do ícone em `build.rs`.
const NUMERO: usize = 1;

const ARQUIVO: &[u8] = include_bytes!("../../../arte/icone.ico");

/// O menor desenho com pelo menos `pontos` de lado, ou o maior deles.
///
/// O de 256 é um PNG, e só o Windows o lê: aqui servem os outros, sem compressão.
pub fn imagem(pontos: f32) -> Option<ColorImage> {
    let numero = |onde: usize| {
        let b = ARQUIVO.get(onde..onde + 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?) as usize)
    };
    // Depois de 6 bytes, cada desenho ocupa 16: o primeiro é o lado, e os últimos 4, a posição.
    // No lado, 256 aparece como 0.
    let entradas = ARQUIVO.get(6..)?.as_chunks::<16>().0;
    let mut lados: Vec<(usize, usize)> = entradas
        .iter()
        .take(usize::from(*ARQUIVO.get(4)?))
        .enumerate()
        .filter(|(_, e)| e[0] > 0)
        .map(|(i, e)| (usize::from(e[0]), 6 + i * 16 + 12))
        .collect();
    lados.sort_unstable();
    let bastante = lados.iter().find(|l| l.0 as f32 >= pontos);
    let &(lado, posicao) = bastante.or(lados.last())?;
    let inicio = numero(posicao)?;
    let cores = inicio + numero(inicio)?;
    let bgra = ARQUIVO.get(cores..cores + lado * lado * 4)?;
    // De baixo para cima, em azul, verde, vermelho e transparência.
    let linhas = bgra.chunks_exact(lado * 4).rev();
    let rgba: Vec<u8> = linhas
        .flat_map(|l| l.as_chunks::<4>().0)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    Some(ColorImage::from_rgba_unmultiplied([lado, lado], &rgba))
}

/// Sem o ícone, a janela funciona do mesmo jeito.
pub fn por(janela: &impl HasWindowHandle) {
    let Ok(RawWindowHandle::Win32(h)) = janela.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    for (qual, medida) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        // SAFETY: um número no lugar do nome é a forma prevista de pedir um recurso, e um ícone
        // compartilhado não precisa ser liberado. A janela existe enquanto `janela` está
        // emprestada.
        unsafe {
            let lado = GetSystemMetrics(medida);
            let programa = GetModuleHandleW(null());
            let nome = NUMERO as *const u16;
            let icone = LoadImageW(programa, nome, IMAGE_ICON, lado, lado, LR_SHARED);
            if !icone.is_null() {
                SendMessageW(h.hwnd.get() as _, WM_SETICON, qual as usize, icone as isize);
            }
        }
    }
}
