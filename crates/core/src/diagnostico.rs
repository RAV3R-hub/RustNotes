//! Diagnóstico opcional: grava em um arquivo local quanto tempo cada leitura levou.
//!
//! Só números e nomes fixos de eventos: nunca o conteúdo, o nome ou o caminho do arquivo aberto.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::contagem::travar;

static SAIDA: OnceLock<Mutex<Saida<BufWriter<File>>>> = OnceLock::new();

thread_local! {
    static TAREFA: Cell<&'static str> = const { Cell::new("varredura") };
}

struct Saida<W> {
    para: W,
    inicio: Instant,
    descarregada: Instant,
}

impl<W: Write> Saida<W> {
    fn nova(mut para: W) -> io::Result<Self> {
        writeln!(para, "ms;evento;valor;espera_ms;duracao_ms")?;
        let agora = Instant::now();
        Ok(Self {
            para,
            inicio: agora,
            descarregada: agora,
        })
    }

    fn linha(&mut self, evento: &str, valor: u64, espera: Duration, duracao: Duration) {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        // Um diagnóstico incompleto não pode atrapalhar a leitura do log.
        let _ = writeln!(
            self.para,
            "{:.0};{evento};{valor};{:.1};{:.1}",
            ms(self.inicio.elapsed()),
            ms(espera),
            ms(duracao)
        );
        if self.descarregada.elapsed() > Duration::from_secs(1) {
            let _ = self.para.flush();
            self.descarregada = Instant::now();
        }
    }
}

/// Começa a gravar em `caminho`, que não pode existir.
pub fn iniciar(caminho: &Path) -> io::Result<()> {
    let saida = Saida::nova(BufWriter::new(File::create_new(caminho)?))?;
    let _ = SAIDA.set(Mutex::new(saida));
    Ok(())
}

pub fn ativo() -> bool {
    SAIDA.get().is_some()
}

pub fn anotar(evento: &'static str, valor: u64, espera: Duration, duracao: Duration) {
    if let Some(s) = SAIDA.get() {
        travar(s).linha(evento, valor, espera, duracao);
    }
}

/// Um valor sem duração.
pub fn valor(evento: &'static str, valor: u64) {
    anotar(evento, valor, Duration::ZERO, Duration::ZERO);
}

/// Grava o que falta. Chamado antes de o programa terminar.
pub fn descarregar() {
    if let Some(s) = SAIDA.get() {
        let _ = travar(s).para.flush();
    }
}

/// Dá nome às próximas leituras desta thread.
pub(crate) fn tarefa(nome: &'static str) {
    TAREFA.set(nome);
}

pub(crate) fn leitura_de_fundo(bytes: u64, espera: Duration, duracao: Duration) {
    if ativo() {
        anotar(TAREFA.get(), bytes, espera, duracao);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grava_uma_linha_por_evento() {
        let mut s = Saida::nova(Vec::new()).unwrap();
        s.linha("tela", 4096, Duration::ZERO, Duration::from_micros(47_300));
        let texto = String::from_utf8(s.para).unwrap();
        let mut linhas = texto.lines();
        assert_eq!(linhas.next(), Some("ms;evento;valor;espera_ms;duracao_ms"));
        let linha = linhas.next().unwrap();
        assert!(linha.ends_with(";tela;4096;0.0;47.3"), "{linha}");
    }
}
