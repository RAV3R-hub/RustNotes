//! Posição na tela e navegação, sem depender da janela.

use std::io;

use rustnotes_core::document::{Document, Row};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Nav {
    Rows(i64),
    PageUp,
    PageDown,
    Start,
    End,
    /// Posição da barra de rolagem, de 0.0 a 1.0.
    Fraction(f64),
}

impl Nav {
    /// Movimentos que tiram a tela do fim, se houver algo acima dela.
    pub fn sobe(self) -> bool {
        match self {
            Nav::Rows(n) => n < 0,
            Nav::Fraction(f) => f < 1.0,
            Nav::PageUp | Nav::Start => true,
            Nav::PageDown | Nav::End => false,
        }
    }
}

/// O que está na tela: `topo` de `fim` é a posição da barra de rolagem.
pub struct Pagina {
    pub topo: u64,
    pub fim: u64,
    pub linhas: Vec<Row>,
}

/// Sem filtro, `top` é o deslocamento em bytes da primeira linha na tela. Com filtro, a
/// posição é o número da linha filtrada.
pub struct Viewer {
    top: u64,
    visible: usize,
    filtrada: Option<Filtrada>,
}

#[derive(Default)]
struct Filtrada {
    numero: u64,
    /// Deslocamento a mostrar quando o filtro chegar lá, e quantas linhas deixar acima.
    esperando: Option<(u64, u64)>,
}

/// Linhas filtradas até agora e se o filtro terminou.
fn filtradas(doc: &Document) -> (u64, bool) {
    let status = doc.filter_status();
    status.map_or((0, true), |s| (s.total, s.terminou || s.erro.is_some()))
}

impl Viewer {
    pub fn novo(visible: usize) -> Self {
        Self {
            top: 0,
            visible: visible.max(1),
            filtrada: None,
        }
    }

    pub fn apply(&mut self, doc: &Document, cmd: Nav) -> io::Result<()> {
        // Uma linha de contexto continua na tela ao mudar de página.
        let pagina = self.visible.saturating_sub(1).max(1) as i64;
        if let Some(f) = &mut self.filtrada {
            let fim = filtradas(doc).0.saturating_sub(self.visible as u64);
            f.esperando = None;
            let novo = match cmd {
                Nav::Rows(n) => f.numero.saturating_add_signed(n),
                Nav::PageDown => f.numero.saturating_add_signed(pagina),
                Nav::PageUp => f.numero.saturating_add_signed(-pagina),
                Nav::Fraction(x) if x < 1.0 => (fim as f64 * x) as u64,
                Nav::Fraction(x) if x.is_nan() => 0,
                Nav::Start => 0,
                Nav::End | Nav::Fraction(_) => fim,
            };
            // Antes de o filtro terminar, a posição pode estar além do fim conhecido.
            f.numero = novo.min(fim.max(f.numero));
            if matches!(cmd, Nav::End) {
                f.numero = fim;
            }
            return Ok(());
        }
        let fim = doc.end_top(self.visible)?;
        let novo = match cmd {
            Nav::Rows(n) => doc.move_by(self.top, n)?,
            Nav::PageDown => doc.move_by(self.top, pagina)?,
            Nav::PageUp => doc.move_by(self.top, -pagina)?,
            Nav::Start => doc.snap(0)?,
            Nav::Fraction(f) if f >= 1.0 => fim,
            // Converter para inteiro satura: negativos e NaN viram 0.
            Nav::Fraction(f) => doc.snap((fim as f64 * f) as u64)?,
            Nav::End => fim,
        };
        self.top = novo.min(fim);
        Ok(())
    }

    /// Leva a linha em `pos` para a tela, com `acima` linhas antes dela.
    pub fn mostrar(&mut self, doc: &Document, pos: u64, acima: u64) -> io::Result<()> {
        if let Some(f) = &mut self.filtrada {
            f.esperando = Some((pos, acima));
            return self.atualizar(doc);
        }
        let fim = doc.end_top(self.visible)?;
        let topo = doc.move_by(doc.snap(pos)?, -(acima as i64))?;
        self.top = topo.min(fim);
        Ok(())
    }

    /// Reposiciona a tela quando o filtro avança. Sem filtro, não faz nada.
    pub fn atualizar(&mut self, doc: &Document) -> io::Result<()> {
        let Some(f) = &mut self.filtrada else {
            return Ok(());
        };
        let (total, terminou) = filtradas(doc);
        if let Some((pos, acima)) = f.esperando
            && let Some(n) = doc.filtered_at(pos)?
            && (n < total || terminou)
        {
            f.numero = n.saturating_sub(acima);
            f.esperando = None;
        }
        if terminou {
            f.numero = f.numero.min(total.saturating_sub(self.visible as u64));
        }
        Ok(())
    }

    /// Chamado depois de trocar o filtro do documento; `pos` vem de `offset`, antes da troca.
    pub fn filtrar(&mut self, doc: &Document, sim: bool, pos: u64) -> io::Result<()> {
        self.filtrada = sim.then(Filtrada::default);
        self.mostrar(doc, pos, 0)
    }

    /// O texto mudou, e o que estava no alto da tela agora está em `pos`.
    pub fn mudar(&mut self, doc: &Document, pos: u64) -> io::Result<()> {
        self.top = pos.min(doc.len());
        self.top = doc.snap(self.top)?.min(doc.end_top(self.visible)?);
        Ok(())
    }

    /// Rola só o necessário para a linha que começa em `linha` aparecer.
    pub fn alcancar(&mut self, doc: &Document, linha: u64) -> io::Result<()> {
        if self.filtrada.is_some() {
            return Ok(());
        }
        if linha < self.top {
            self.top = linha;
            return Ok(());
        }
        // A tela em que ela é a última.
        let topo = doc.move_by(linha, 1 - self.visible as i64)?;
        self.top = self.top.max(topo);
        Ok(())
    }

    /// Deslocamento da primeira linha na tela.
    pub fn offset(&self, doc: &Document) -> io::Result<u64> {
        Ok(match &self.filtrada {
            None => self.top,
            Some(Filtrada {
                esperando: Some((pos, _)),
                ..
            }) => *pos,
            Some(f) => {
                let linha = doc.filtered_rows(f.numero, 1)?.pop();
                linha.map_or(self.top, |l| l.offset)
            }
        })
    }

    pub fn no_fim(&self, doc: &Document) -> io::Result<bool> {
        Ok(match &self.filtrada {
            None => self.top >= doc.end_top(self.visible)?,
            Some(f) => {
                let (total, terminou) = filtradas(doc);
                let fim = total.saturating_sub(self.visible as u64);
                terminou && f.esperando.is_none() && f.numero >= fim
            }
        })
    }

    /// Existe algo acima da última tela?
    pub fn tem_acima(&self, doc: &Document) -> io::Result<bool> {
        Ok(match self.filtrada {
            None => doc.end_top(self.visible)? > doc.snap(0)?,
            Some(_) => filtradas(doc).0 > self.visible as u64,
        })
    }

    pub fn pagina(&self, doc: &Document) -> io::Result<Pagina> {
        Ok(match &self.filtrada {
            None => Pagina {
                topo: self.top,
                fim: doc.end_top(self.visible)?,
                linhas: doc.rows(self.top, self.visible)?,
            },
            Some(f) => Pagina {
                topo: f.numero,
                fim: filtradas(doc).0.saturating_sub(self.visible as u64),
                linhas: doc.filtered_rows(f.numero, self.visible)?,
            },
        })
    }

    pub fn visiveis(&self) -> usize {
        self.visible
    }

    /// Muda a quantidade de linhas visíveis sem deixar espaço vazio no fim.
    pub fn resize(&mut self, doc: &Document, visible: usize) -> io::Result<()> {
        self.visible = visible.max(1);
        if self.filtrada.is_none() {
            self.top = self.top.min(doc.end_top(self.visible)?);
        }
        self.atualizar(doc)
    }
}

/// Une pedidos acumulados: um salto torna inúteis os anteriores, e passos seguidos se somam.
pub fn coalesce(cmds: impl IntoIterator<Item = Nav>) -> Vec<Nav> {
    let mut saida: Vec<Nav> = Vec::new();
    for cmd in cmds {
        match (cmd, saida.last_mut()) {
            (Nav::Rows(n), Some(Nav::Rows(m))) => *m = m.saturating_add(n),
            (Nav::Rows(_) | Nav::PageUp | Nav::PageDown, _) => saida.push(cmd),
            _ => {
                saida.clear();
                saida.push(cmd);
            }
        }
    }
    saida
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustnotes_core::source::MemSource;
    use std::sync::Arc;

    /// 100 linhas de 3 bytes: "00\n" a "99\n".
    fn cenario() -> (Document, Viewer) {
        let t: String = (0..100).map(|i| format!("{i:02}\n")).collect();
        let fonte = Arc::new(MemSource(t.into_bytes()));
        let doc = Document::from_source(fonte, None).unwrap();
        let v = Viewer::novo(10);
        (doc, v)
    }

    fn depois_de(cmds: &[Nav]) -> u64 {
        let (doc, mut v) = cenario();
        for c in cmds {
            v.apply(&doc, *c).unwrap();
        }
        v.top / 3
    }

    #[test]
    fn fim_mostra_as_ultimas_linhas() {
        assert_eq!(depois_de(&[Nav::End]), 90);
        assert_eq!(depois_de(&[Nav::End, Nav::PageDown]), 90);
        assert_eq!(depois_de(&[Nav::End, Nav::Rows(3)]), 90);
    }

    #[test]
    fn pagina_mantem_uma_linha_de_contexto() {
        assert_eq!(depois_de(&[Nav::PageDown]), 9);
        assert_eq!(depois_de(&[Nav::PageDown, Nav::PageUp]), 0);
        assert_eq!(depois_de(&[Nav::PageUp]), 0);
    }

    #[test]
    fn fracoes_extremas_equivalem_a_inicio_e_fim() {
        assert_eq!(depois_de(&[Nav::End, Nav::Fraction(0.0)]), 0);
        assert_eq!(depois_de(&[Nav::End, Nav::Fraction(-1.0)]), 0);
        assert_eq!(depois_de(&[Nav::Fraction(1.0)]), 90);
        assert_eq!(depois_de(&[Nav::Fraction(0.5)]), 45);
        assert_eq!(depois_de(&[Nav::Fraction(f64::NAN)]), 0);
        assert_eq!(depois_de(&[Nav::End, Nav::Start]), 0);
    }

    #[test]
    fn posicao_no_meio_da_linha_vai_ao_inicio_dela() {
        let (doc, mut v) = cenario();
        for (pos, acima, topo) in [(61, 0, 20), (61, 5, 15), (6, 5, 0), (u64::MAX, 0, 90)] {
            v.mostrar(&doc, pos, acima).unwrap();
            assert_eq!(v.top / 3, topo);
        }
    }

    #[test]
    fn janela_maior_puxa_o_topo_para_cima() {
        let (doc, mut v) = cenario();
        v.apply(&doc, Nav::End).unwrap();
        v.resize(&doc, 30).unwrap();
        assert_eq!(v.top / 3, 70);
        v.resize(&doc, 5).unwrap();
        assert_eq!(v.top / 3, 70);
    }

    #[test]
    fn une_pedidos_velhos() {
        use Nav::*;
        assert_eq!(coalesce([Rows(3), Rows(-1), Rows(4)]), [Rows(6)]);
        assert_eq!(
            coalesce([Rows(3), Fraction(0.1), Fraction(0.7)]),
            [Fraction(0.7)]
        );
        assert_eq!(coalesce([End, Rows(-2), Rows(-3)]), [End, Rows(-5)]);
        assert_eq!(coalesce([PageDown, PageDown]), [PageDown, PageDown]);
        assert_eq!(coalesce([PageDown, Start]), [Start]);
    }
}
