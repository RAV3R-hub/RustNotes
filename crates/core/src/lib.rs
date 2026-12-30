//! Núcleo do RustNotes: leitura de arquivos gigantes com pouca memória, sem interface.

pub mod area;
pub mod cabecalho;
pub mod cache;
pub mod consulta;
pub mod contagem;
pub mod copia;
pub mod criterio;
pub mod diagnostico;
pub mod document;
pub mod edicao;
pub mod encoding;
pub mod extrair;
pub mod favoritos;
pub mod fio;
pub mod gravacao;
pub mod index;
#[cfg(test)]
mod logs_de_teste;
pub mod pacote;
pub(crate) mod partes;
pub mod periodo;
pub mod preferencias;
pub(crate) mod procura;
pub mod salvar;
pub mod solto;
pub mod source;
pub mod tarefas;
mod turno;
pub mod varredura;
mod vez;
