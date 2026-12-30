//! Depois da meia-noite, avisa a quem acompanha o log de ontem que o de hoje já existe.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use rustnotes_core::favoritos::conferente::Situacao;
use rustnotes_core::favoritos::modelo::Dia;

use super::{Painel, normal};

/// Depois disto, ninguém mais pergunta pelo log novo.
const ESPERA: Duration = Duration::from_secs(30 * 60);
/// De quanto em quanto tempo conferir se o dia mudou, em uma tela parada.
const RELOGIO: Duration = Duration::from_secs(20);

/// Uma aba com um log do dia.
pub(in super::super) struct Aberta<'a> {
    pub aba: u64,
    pub caminho: &'a Path,
    /// Ligado ou pausado.
    pub ao_vivo: bool,
}

/// Uma aba que ficou com o log do dia anterior.
pub(super) struct Virada {
    aba: u64,
    caminho: String,
    pub favorito: String,
    ate: Instant,
    /// O de hoje já apareceu.
    achado: Option<(PathBuf, String)>,
}

impl Virada {
    pub fn procura(&self) -> bool {
        self.achado.is_none()
    }
}

impl Painel {
    pub(in super::super) fn acompanhar(&mut self, ctx: &egui::Context, abas: &[Aberta<'_>]) {
        let (hoje, agora) = ((self.hoje)(), Instant::now());
        let continua = |v: &Virada| {
            let na_aba = |a: &&Aberta<'_>| a.aba == v.aba && normal(a.caminho) == v.caminho;
            abas.iter().any(|a| na_aba(&a))
        };
        self.viradas.retain(continua);
        if self.dia_visto != Some(hoje) {
            self.virar(hoje, agora, abas);
        }
        for i in 0..self.viradas.len() {
            if !self.viradas[i].procura() {
                continue;
            }
            let Some(item) = self.item(&self.viradas[i].favorito) else {
                continue;
            };
            let Ok(a) = &item.alvo else {
                continue;
            };
            let r = self.conferente.resposta(a, hoje, agora);
            if r.situacao == Situacao::Encontrado {
                self.viradas[i].achado = r.nome.map(|n| (a.pasta.join(&n), n));
            }
        }
        // Quem já está com o de hoje aberto não precisa do aviso.
        let abertos: Vec<_> = abas.iter().map(|a| normal(a.caminho)).collect();
        self.viradas.retain(|v| match &v.achado {
            Some((c, _)) => !abertos.contains(&normal(c)),
            None => agora < v.ate,
        });
        if !self.itens.is_empty() && abas.iter().any(|a| a.ao_vivo) {
            ctx.request_repaint_after(RELOGIO);
        }
    }

    fn virar(&mut self, hoje: Dia, agora: Instant, abas: &[Aberta<'_>]) {
        let antes = self.dia_visto.replace(hoje);
        let velhas = std::mem::take(&mut self.viradas);
        // Um relógio que voltou não é uma virada.
        let Some(antes) = antes.filter(|a| *a < hoje) else {
            return;
        };
        for a in abas.iter().filter(|a| a.ao_vivo) {
            let caminho = normal(a.caminho);
            let esperava = velhas.iter().find(|v| v.aba == a.aba);
            let do_dia = || {
                let nome = a.caminho.file_name()?.to_string_lossy();
                let pasta = normal(a.caminho.parent()?);
                let item = self.itens.iter().find(|i| {
                    i.alvo.as_ref().is_ok_and(|x| {
                        normal(&x.pasta) == pasta && x.modelo.dia_de(&nome) == Some(antes)
                    })
                })?;
                Some(item.favorito.id.clone())
            };
            if let Some(favorito) = esperava.map(|v| v.favorito.clone()).or_else(do_dia) {
                self.viradas.push(Virada {
                    aba: a.aba,
                    caminho,
                    favorito,
                    ate: agora + ESPERA,
                    achado: None,
                });
            }
        }
    }

    /// O nome do log de hoje, se esta aba ficou com o de ontem.
    pub(in super::super) fn virada_de(&self, aba: u64) -> Option<&str> {
        let v = self.viradas.iter().find(|v| v.aba == aba)?;
        v.achado.as_ref().map(|a| &*a.1)
    }

    pub(in super::super) fn responder_a_virada(&mut self, aba: u64, abrir: bool) {
        if let Some(i) = self.viradas.iter().position(|v| v.aba == aba) {
            let v = self.viradas.remove(i);
            self.abrir.extend(v.achado.filter(|_| abrir).map(|a| a.0));
        }
    }
}
