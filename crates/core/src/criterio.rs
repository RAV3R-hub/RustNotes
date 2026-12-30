//! O que uma linha precisa ter para aparecer: texto, período e campos do log.

use std::ops::Range;
use std::sync::Arc;

use crate::cabecalho::{Colunas, Comeco, Data, Formato};
use crate::consulta::Padrao;
use crate::encoding::TextEncoding;
use crate::source::ByteSource;
use crate::varredura::Varredura;

/// Todos precisam valer.
#[derive(Clone, Default)]
pub struct Criterios {
    pub textos: Vec<Arc<Padrao>>,
    pub registro: Option<Arc<Registro>>,
}

impl Criterios {
    pub fn vazios(&self) -> bool {
        self.textos.is_empty() && self.registro.is_none()
    }
}

/// Os critérios e a parte do arquivo que eles dispensam ler.
#[derive(Clone, Default)]
pub(crate) struct Filtragem {
    pub criterios: Criterios,
    /// Ver `Varredura::pulos`.
    pub pulos: Arc<[Range<u64>]>,
}

impl Filtragem {
    pub fn varrer<T>(
        &self,
        fonte: &dyn ByteSource,
        enc: TextEncoding,
        conteudo: Range<u64>,
        datas_de: u64,
        f: impl FnOnce(&Varredura) -> T,
    ) -> T {
        let padroes: Vec<&Padrao> = self.criterios.textos.iter().map(|p| &**p).collect();
        f(&Varredura {
            fonte,
            enc,
            padroes: &padroes,
            registro: self.criterios.registro.as_deref(),
            pulos: &self.pulos,
            datas_de,
            conteudo,
        })
    }
}

/// O que o cabeçalho de uma linha precisa ter. As linhas sem cabeçalho seguem a anterior.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registro {
    pub formato: Formato,
    /// Em milissegundos, como em `Data`. Os dois extremos valem.
    pub de: Option<i64>,
    pub ate: Option<i64>,
    pub campos: Campos,
}

/// Em cada campo, qualquer um dos valores serve. Sem valores, tudo serve.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Campos {
    /// Sem os zeros à esquerda.
    pid: Vec<String>,
    thread: Vec<String>,
    /// Em minúsculas.
    sessao: Vec<String>,
}

fn sem_zeros(n: &str) -> &str {
    n.trim_start_matches('0')
}

fn valores(texto: &str) -> impl Iterator<Item = &str> {
    texto.split(',').map(str::trim).filter(|v| !v.is_empty())
}

fn numeros(texto: &str, nome: &str) -> Result<Vec<String>, String> {
    let ler = |v: &str| {
        if v.bytes().all(|b| b.is_ascii_digit()) {
            Ok(sem_zeros(v).to_owned())
        } else {
            Err(format!("{nome}: use só números, separados por vírgula."))
        }
    };
    valores(texto).map(ler).collect()
}

impl Campos {
    /// Os valores vêm separados por vírgula. O erro é uma mensagem pronta para a tela.
    pub fn ler(pid: &str, thread: &str, sessao: &str) -> Result<Self, String> {
        let sessao = valores(sessao).map(str::to_lowercase);
        Ok(Self {
            pid: numeros(pid, "PID")?,
            thread: numeros(thread, "Thread")?,
            sessao: sessao.collect(),
        })
    }

    pub fn vazios(&self) -> bool {
        self.pid.is_empty() && self.thread.is_empty() && self.sessao.is_empty()
    }

    fn casa(&self, c: &Colunas) -> bool {
        let numero = |valores: &[String], coluna: &[u8]| {
            let zeros = coluna.iter().take_while(|b| **b == b'0').count();
            valores.is_empty() || valores.iter().any(|v| v.as_bytes() == &coluna[zeros..])
        };
        let sessao = |coluna: &[u8]| {
            if self.sessao.is_empty() {
                return true;
            }
            if coluna.is_ascii() {
                let mesma = |v: &String| v.as_bytes().eq_ignore_ascii_case(coluna);
                return self.sessao.iter().any(mesma);
            }
            let coluna = String::from_utf8_lossy(coluna).to_lowercase();
            self.sessao.contains(&coluna)
        };
        numero(&self.pid, c.pid) && numero(&self.thread, c.thread) && sessao(c.sessao)
    }
}

impl Registro {
    /// `None` se a linha não tem cabeçalho.
    pub(crate) fn examinar(&self, comeco: &Comeco) -> Option<(Data, bool)> {
        let (data, fim) = comeco.data(self.formato)?;
        let no_periodo = self.de.is_none_or(|t| data.instante >= t)
            && self.ate.is_none_or(|t| data.instante <= t);
        let casa = no_periodo
            && (self.campos.vazios() || comeco.colunas(fim).is_some_and(|c| self.campos.casa(&c)));
        Some((data, casa))
    }

    pub fn tem_periodo(&self) -> bool {
        self.de.is_some() || self.ate.is_some()
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::encoding::TextEncoding;

    fn casa(campos: &Campos, linha: &str) -> bool {
        let r = Registro {
            formato: Formato::Iso,
            de: None,
            ate: None,
            campos: campos.clone(),
        };
        let c = Comeco::novo(linha.as_bytes(), TextEncoding::Utf8);
        r.examinar(&c).unwrap().1
    }

    fn linha(pid: &str, thread: &str, sessao: &str) -> String {
        format!("2026-01-02T03:04:05.678-0300 {pid} {thread} 4 {sessao} ROOT:a:01 CONN 15282 AS-6")
    }

    #[test]
    fn compara_a_coluna_inteira() {
        let ler = |p, t, s| Campos::ler(p, t, s).unwrap();
        let pid = ler("15282", "", "");
        assert!(casa(&pid, &linha("015282", "7", "AS-1")));
        assert!(!casa(&pid, &linha("152820", "7", "AS-1")));
        assert!(!casa(&pid, &linha("7", "15282", "AS-1")), "é a thread");
        assert!(casa(&ler("0015282", "", ""), &linha("15282", "7", "AS-1")));
        let sessao = ler("", "", "as-6");
        assert!(casa(&sessao, &linha("1", "2", "AS-6")));
        assert!(!casa(&sessao, &linha("1", "2", "AS-60")));
        assert!(!casa(&sessao, &linha("1", "2", "XAS-6")));
        assert!(casa(&ler("", "", "-"), &linha("1", "2", "-")));
        assert!(casa(&ler("", "", "sessão"), &linha("1", "2", "SESSÃO")));
        assert!(casa(&ler("0", "", ""), &linha("000", "2", "x")));
    }

    #[test]
    fn varios_valores_e_varios_campos() {
        let c = Campos::ler(" 1, 2,,", "", "AS-6, AS-7").unwrap();
        assert!(casa(&c, &linha("2", "9", "AS-7")));
        assert!(!casa(&c, &linha("3", "9", "AS-7")));
        assert!(!casa(&c, &linha("2", "9", "AS-8")));
        assert!(Campos::ler(" , ", "", "").unwrap().vazios());
        assert_eq!(
            Campos::ler("", "12a", "").unwrap_err(),
            "Thread: use só números, separados por vírgula."
        );
    }

    #[test]
    fn sem_as_colunas_so_o_periodo_vale() {
        let comum = "2026-01-02 03:04:05 INFO oi";
        assert!(casa(&Campos::default(), comum));
        assert!(!casa(&Campos::ler("", "", "INFO").unwrap(), comum));
    }

    #[test]
    fn os_extremos_do_periodo_valem() {
        let c = Comeco::novo(b"2026-01-02 03:04:05.678", TextEncoding::Utf8);
        let t = c.data(Formato::Iso).unwrap().0.instante;
        let ver = |de, ate| {
            let r = Registro {
                formato: Formato::Iso,
                de,
                ate,
                campos: Campos::default(),
            };
            r.examinar(&c).unwrap().1
        };
        assert!(ver(Some(t), Some(t)));
        assert!(!ver(Some(t + 1), None) && !ver(None, Some(t - 1)));
        assert!(ver(Some(t - 1), None) && ver(None, Some(t + 1)));
    }
}
