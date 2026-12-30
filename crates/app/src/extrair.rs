//! A gravação das linhas filtradas em um arquivo novo, do pedido à mensagem final.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustnotes_core::document::Document;
use rustnotes_core::extrair::{Extraido, Extrato, Resumo};
use rustnotes_core::gravacao::Destino;
use rustnotes_core::pacote::tamanho_legivel;

use crate::leitura::{Versao, milhar, porcento};

const CANCELADA: &str = "Gravação cancelada. O resultado não foi gravado.";

/// O que a tela mostra. Fica até alguém responder ou fechar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gravacao {
    /// Só começa se alguém concordar.
    Confirmar {
        caminho: PathBuf,
        /// Bytes pela rede.
        ler: u64,
        /// Já existe um arquivo com este nome.
        substitui: bool,
    },
    /// Em porcentagem.
    Andando {
        caminho: PathBuf,
        feito: u32,
    },
    /// Tudo foi gravado, mas o nome não pôde ser usado.
    SemNome {
        caminho: PathBuf,
        motivo: String,
    },
    Pronta {
        caminho: PathBuf,
        texto: String,
        /// Falta uma parte do texto.
        dano: Option<String>,
    },
    Aviso(String),
    Erro(String),
}

impl Gravacao {
    /// Fechar agora perderia o que já foi feito.
    pub fn em_andamento(&self) -> bool {
        matches!(self, Self::Andando { .. } | Self::SemNome { .. })
    }
}

/// A gravação de uma aba. Só há uma por vez.
#[derive(Default)]
pub struct Gravador {
    pub estado: Option<Arc<Gravacao>>,
    a_confirmar: Option<(Destino, Versao)>,
    /// A gravação e o arquivo aberto de onde ela veio.
    extrato: Option<(Extrato, u64)>,
    caminho: PathBuf,
}

impl Gravador {
    fn mostrar(&mut self, g: Gravacao) {
        self.estado = Some(Arc::new(g));
    }

    pub fn andando(&self) -> Option<u32> {
        match self.estado.as_deref() {
            Some(Gravacao::Andando { feito, .. }) => Some(*feito),
            _ => None,
        }
    }

    /// `pedida` é o que estava na tela no clique, antes de alguém escolher o nome.
    pub fn pedir(
        &mut self,
        doc: &Document,
        (pedida, atual): (Versao, Versao),
        caminho: &Path,
        ao_vivo: bool,
    ) {
        if self.extrato.is_some() {
            return;
        }
        self.caminho = caminho.to_owned();
        // Desde já: um arquivo que surgir depois disto não foi confirmado por ninguém.
        let destino = match Destino::novo(caminho) {
            Ok(d) => d,
            Err(e) => return self.mostrar(Gravacao::Erro(e)),
        };
        // O diálogo pergunta antes, mas nem todo programa que o substitui faz isso.
        let substitui = destino.substitui();
        let ler = doc.leria_da_rede().unwrap_or(0);
        self.a_confirmar = Some((destino, pedida));
        if pedida == atual && (substitui || ler > 0) {
            let caminho = caminho.to_owned();
            return self.mostrar(Gravacao::Confirmar {
                caminho,
                ler,
                substitui,
            });
        }
        self.confirmar(doc, atual, ao_vivo);
    }

    pub fn confirmar(&mut self, doc: &Document, atual: Versao, ao_vivo: bool) {
        let Some((destino, pedida)) = self.a_confirmar.take() else {
            return;
        };
        if pedida != atual {
            let texto = "O arquivo aberto mudou. Clique em Extrair… de novo.";
            return self.mostrar(Gravacao::Aviso(texto.into()));
        }
        match doc.extrair(destino, ao_vivo) {
            Ok(e) => {
                self.extrato = Some((e, atual.geracao()));
                self.acompanhar();
            }
            Err(e) => self.mostrar(Gravacao::Erro(e)),
        }
    }

    /// O texto foi fechado antes de a gravação começar.
    pub fn sem_texto(&mut self) {
        self.a_confirmar = None;
        if self.extrato.is_none() {
            let texto = "O texto que seria gravado foi fechado. Nada foi gravado.";
            self.mostrar(Gravacao::Aviso(texto.into()));
        }
    }

    /// Outro nome para o que já foi gravado.
    pub fn usar_nome(&mut self, caminho: &Path) {
        if !matches!(self.estado.as_deref(), Some(Gravacao::SemNome { .. })) {
            return;
        }
        if let Some((e, _)) = &self.extrato {
            self.caminho = caminho.to_owned();
            let r = e.usar_nome(caminho);
            self.terminar(r);
        }
    }

    pub fn cancelar(&mut self) {
        match self.estado.as_deref() {
            Some(Gravacao::Confirmar { .. }) => {
                self.a_confirmar = None;
                self.estado = None;
            }
            // O resultado vem em seguida, e ainda pode ser o de uma gravação que terminou.
            Some(Gravacao::Andando { .. }) => {
                if let Some((e, _)) = &self.extrato {
                    e.cancelar();
                }
            }
            Some(Gravacao::SemNome { .. }) => {
                self.extrato = None; // apaga o que foi gravado
                self.mostrar(Gravacao::Aviso(CANCELADA.into()));
            }
            _ => {}
        }
    }

    /// Se o texto vinha deste arquivo aberto, que deixou de existir.
    pub fn cancelar_se_for(&mut self, geracao: u64) {
        if self.extrato.as_ref().is_some_and(|(_, g)| *g == geracao) {
            self.cancelar();
        }
    }

    pub fn dispensar(&mut self) {
        let espera_resposta =
            |g: &Gravacao| g.em_andamento() || matches!(g, Gravacao::Confirmar { .. });
        if !self.estado.as_deref().is_some_and(espera_resposta) {
            self.estado = None;
        }
    }

    /// Devolve `true` se há novidade para mostrar.
    pub fn acompanhar(&mut self) -> bool {
        let Some((e, _)) = &self.extrato else {
            return false;
        };
        if let Some(r) = e.resultado() {
            self.terminar(r);
            return true;
        }
        if matches!(self.estado.as_deref(), Some(Gravacao::SemNome { .. })) {
            return false;
        }
        let feito = porcento(e.progresso());
        let mudou = self.andando() != Some(feito);
        if mudou {
            let caminho = self.caminho.clone();
            self.mostrar(Gravacao::Andando { caminho, feito });
        }
        mudou
    }

    fn terminar(&mut self, r: Extraido) {
        let caminho = self.caminho.clone();
        let estado = match r {
            Extraido::SemNome { motivo } => Gravacao::SemNome { caminho, motivo },
            Extraido::Pronto { caminho, resumo } => Gravacao::Pronta {
                texto: gravadas(&caminho, &resumo),
                dano: resumo.dano,
                caminho,
            },
            Extraido::Vazio => {
                Gravacao::Aviso("Nenhuma linha passou no filtro. Nenhum arquivo foi criado.".into())
            }
            Extraido::Cancelado => Gravacao::Aviso(CANCELADA.into()),
            Extraido::Erro(e) => Gravacao::Erro(format!("O resultado não foi gravado. {e}")),
        };
        if !matches!(estado, Gravacao::SemNome { .. }) {
            self.extrato = None;
        }
        self.mostrar(estado);
    }
}

pub fn so_o_nome(caminho: &Path) -> String {
    let nome = caminho.file_name().unwrap_or_default();
    nome.to_string_lossy().into_owned()
}

fn gravadas(caminho: &Path, r: &Resumo) -> String {
    let linhas = match r.linhas {
        1 => "Gravada 1 linha".into(),
        n => format!("Gravadas {} linhas", milhar(n)),
    };
    let mut texto = format!(
        "{linhas} ({}) em {}.",
        tamanho_legivel(r.bytes),
        so_o_nome(caminho)
    );
    if r.so_o_periodo {
        texto += " Só o trecho do período foi lido.";
    }
    if r.ultima_de_fora {
        texto += " A última linha ficou de fora, porque ainda estava sendo escrita.";
    }
    texto
}

/// `agente.log` vira `agente-filtrado.log`. Um nome de dentro de um pacote pode ter pastas.
pub fn nome_sugerido(origem: &str) -> String {
    let nome = origem.rsplit(['/', '\\']).next().unwrap_or_default();
    let aceito = |c: char| {
        let proibido = matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control();
        if proibido { '_' } else { c }
    };
    let inteiro: String = nome.chars().map(aceito).collect();
    let conhecidas = [
        "log", "txt", "csv", "json", "xml", "gz", "zip", "tar", "tgz", "7z",
    ];
    let mut nome = inteiro.as_str();
    while let Some((antes, extensao)) = nome.rsplit_once('.')
        && !antes.is_empty()
        && conhecidas.contains(&extensao.to_lowercase().as_str())
    {
        nome = antes;
    }
    format!("{nome}-filtrado.log")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sugere_um_nome_que_o_windows_aceita() {
        for (origem, nome) in [
            ("agente.log", "agente-filtrado.log"),
            ("agente.2026-01-02.log", "agente.2026-01-02-filtrado.log"),
            ("app.LOG.gz", "app-filtrado.log"),
            ("pasta/sub/servidor.txt", "servidor-filtrado.log"),
            ("a:b?.log", "a_b_-filtrado.log"),
            ("sem extensão", "sem extensão-filtrado.log"),
            (".log", ".log-filtrado.log"),
        ] {
            assert_eq!(nome_sugerido(origem), nome);
        }
    }

    #[test]
    fn a_mensagem_diz_o_que_ficou_de_fora() {
        let r = Resumo {
            linhas: 31_703,
            bytes: 5 << 20,
            ..Resumo::default()
        };
        let texto = gravadas(Path::new(r"C:\x\a.log"), &r);
        assert_eq!(texto, "Gravadas 31.703 linhas (5,0 MB) em a.log.");
        let r = Resumo {
            linhas: 1,
            ultima_de_fora: true,
            so_o_periodo: true,
            ..r
        };
        let texto = gravadas(Path::new("a.log"), &r);
        assert!(texto.starts_with("Gravada 1 linha ("));
        assert!(texto.contains("última linha ficou de fora") && texto.contains("Só o trecho"));
    }
}
