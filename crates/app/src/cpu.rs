//! A janela sem placa de vídeo, para quando não há OpenGL 2.0. É o caso da Área de Trabalho
//! Remota do Windows Server, que só oferece o OpenGL 1.1.

mod janela;
pub(crate) mod pintor;
mod tela;

#[cfg(test)]
mod testes;

pub use janela::abrir;
