//! A edição, na thread de leitura: o cursor, as mudanças no texto e o salvamento.
//!
//! O cursor é daqui, e não da janela: o que é digitado enquanto a tela não chega entra no lugar
//! certo.

use std::collections::VecDeque;

use rustnotes_core::copia::Ponto;
use rustnotes_core::document::{Direcao, Passo};
use rustnotes_core::edicao::{Cursor, Feito, Modo};
use rustnotes_core::gravacao::Destino;
use rustnotes_core::salvar::{Aceito, Duvida, Salvamento, Salvando, Salvo};

use super::*;
use crate::extrair::so_o_nome;
use crate::ui::{caractere_na_coluna, coluna_do_caractere};

/// Salvar até isto é rápido: o que for digitado durante o salvamento espera.
const ARQUIVO_PEQUENO: u64 = 64 << 20;
/// Sem ninguém digitar por este tempo, a busca recomeça no texto novo.
const ESPERA_DA_BUSCA: Duration = Duration::from_millis(500);
/// Para saber onde foi parar um lugar de uma tela antiga.
const MUDANCAS_LEMBRADAS: usize = 256;
/// Logo depois de salvar, um antivírus pode estar com o arquivo.
const TENTATIVAS_DE_ABRIR: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Andada {
    Passo(Passo),
    Linhas(i64),
    Paginas(i64),
}

/// O que alguém pede no modo de edição.
#[derive(Debug)]
pub enum Comando {
    Escrever(String),
    Colar(String),
    Apagar(Passo),
    Copiar,
    Recortar,
    Desfazer,
    Refazer,
    Andar {
        como: Andada,
        /// Leva junto o fim da seleção.
        estende: bool,
    },
    /// Com o mouse, em uma tela com esta versão.
    Selecionar(Marcado),
    SelecionarTudo,
    Salvar,
    SalvarComo(PathBuf),
    /// A resposta à pergunta que está na tela.
    Confirmar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marcado {
    pub faixa: Faixa,
    /// O cursor fica no começo, e não no fim.
    pub ao_contrario: bool,
    pub versao: Versao,
}

impl Comando {
    /// Depois disto pode haver algo a salvar.
    pub fn muda(&self) -> bool {
        match self {
            Self::Escrever(_)
            | Self::Colar(_)
            | Self::Apagar(_)
            | Self::Recortar
            | Self::Desfazer
            | Self::Refazer => true,
            Self::Copiar
            | Self::Andar { .. }
            | Self::Selecionar(_)
            | Self::SelecionarTudo
            | Self::Salvar
            | Self::SalvarComo(_)
            | Self::Confirmar => false,
        }
    }
}

/// O que a janela precisa saber mesmo com a aba escondida.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResumoDaEdicao {
    /// Fechar agora perderia mudanças.
    pub modificado: bool,
    pub desfazer: bool,
    pub refazer: bool,
    pub salvando: bool,
    /// O último comando atendido.
    pub seq: u64,
}

/// O cursor na tela.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VistaDaEdicao {
    pub ancora: Ponto,
    pub foco: Ponto,
    pub seq: u64,
    /// Muda quando o cursor precisa aparecer.
    pub rolar: u64,
    /// Bytes que outro programa acrescentou ao arquivo.
    pub novas_no_disco: u64,
}

/// O salvamento, como a tela mostra. Fica até alguém responder ou mudar o texto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Salvar {
    Confirmar {
        texto: String,
        botao: &'static str,
    },
    /// Em porcentagem.
    Andando {
        nome: String,
        feito: u32,
        /// Não dá mais para cancelar.
        terminando: bool,
        /// Na rede: esperando para saber se o original parou de crescer.
        conferindo: bool,
    },
    Pronto {
        texto: String,
        /// Há mais a dizer do que "salvo".
        atencao: bool,
    },
    Erro {
        texto: String,
        /// Salvar com outro nome resolveria.
        outro_nome: bool,
    },
}

#[derive(Clone)]
enum Alvo {
    Original(Aceito),
    Outro(PathBuf),
}

/// O modo de edição do arquivo aberto.
pub(super) struct EmEdicao {
    cursor: Cursor,
    /// Onde subir e descer tentam ficar.
    coluna: Option<usize>,
    seq: u64,
    rolar: u64,
    mudancas: VecDeque<(u64, Feito)>,
    /// A busca ainda não leu o texto depois desta mudança.
    mudou_em: Option<Instant>,
    novas_no_disco: u64,
    salvando: Option<(Salvando, Alvo)>,
    a_confirmar: Option<(Alvo, Option<Destino>)>,
    estado: Option<Arc<Salvar>>,
    /// A seleção só é apagada depois de chegar à área de transferência.
    recortando: bool,
    /// O trecho que está sendo copiado.
    copiado: Range<u64>,
    /// Espera um recorte ou um salvamento terminar.
    fila: VecDeque<(Comando, u64)>,
    /// Já foi salvo, mas o arquivo novo não abriu.
    fechado: bool,
}

fn ao_ler(e: io::Error) -> String {
    format!("Não foi possível ler o arquivo: {e}")
}

impl Aberto {
    /// O texto pode mudar.
    pub(super) fn editando(&self) -> bool {
        self.edicao.is_some()
    }

    fn permitir_edicao(&mut self, marcado: Option<Marcado>) -> io::Result<Result<(), String>> {
        if self.editando() {
            return Ok(Ok(()));
        }
        // O que já chegou ao arquivo faz parte do que será editado.
        if !self.doc.em_pacote()
            && let Ok(Mudanca::Cresceu { para, .. }) = self.doc.conferir()
        {
            let topo = self.viewer.offset(&self.doc)?;
            if self.doc.acompanhar_ate(para)? {
                self.refazer_termos(topo)?;
            }
        }
        if let Err(e) = self.doc.permitir_edicao() {
            return Ok(Err(e));
        }
        self.conferindo = None;
        self.novo = None;
        self.confirmando = false;
        self.ao_vivo = AoVivo::Desligado;
        self.visto = self.doc.len();
        self.doc.set_search(self.busca.padrao.clone());
        let topo = self.viewer.offset(&self.doc)?;
        self.edicao = Some(EmEdicao {
            cursor: Cursor::em(topo),
            coluna: None,
            seq: 0,
            rolar: 0,
            mudancas: VecDeque::new(),
            mudou_em: None,
            novas_no_disco: 0,
            salvando: None,
            a_confirmar: None,
            estado: None,
            recortando: false,
            copiado: 0..0,
            fila: VecDeque::new(),
            fechado: false,
        });
        Ok(match marcado {
            Some(m) => self.selecionar(m),
            None => Ok(()),
        })
    }

    /// O que não foi salvo se perde.
    fn encerrar_edicao(&mut self) -> io::Result<()> {
        if self.edicao.take().is_none() {
            return Ok(());
        }
        let topo = self.viewer.offset(&self.doc)?;
        self.doc.encerrar_edicao();
        self.revisao += 1;
        self.atual = None;
        self.visto = self.doc.len();
        self.conferido = None;
        self.viewer.mudar(&self.doc, topo)?;
        self.refazer_termos(topo.min(self.doc.len()))
    }

    pub(super) fn resumo_da_edicao(&self) -> Option<ResumoDaEdicao> {
        let (e, d) = (self.edicao.as_ref()?, self.doc.edicao()?);
        Some(ResumoDaEdicao {
            modificado: d.modificado && !e.fechado,
            desfazer: d.desfazer,
            refazer: d.refazer,
            salvando: e.salvando.is_some(),
            seq: e.seq,
        })
    }

    pub(super) fn vista_da_edicao(&self) -> io::Result<Option<VistaDaEdicao>> {
        let Some(e) = &self.edicao else {
            return Ok(None);
        };
        Ok(Some(VistaDaEdicao {
            ancora: self.doc.ponto(e.cursor.ancora)?,
            foco: self.doc.ponto(e.cursor.foco)?,
            seq: e.seq,
            rolar: e.rolar,
            novas_no_disco: e.novas_no_disco,
        }))
    }

    /// O arquivo do disco cresceu. Devolve `true` se isso é novidade.
    pub(super) fn cresceu_na_edicao(&mut self, bytes: u64) -> bool {
        let e = self.edicao.as_mut();
        e.is_some_and(|e| std::mem::replace(&mut e.novas_no_disco, bytes) != bytes)
    }

    /// Quanto esperar, no máximo, até olhar de novo.
    pub(super) fn espera_da_edicao(&self) -> Option<Duration> {
        let e = self.edicao.as_ref()?;
        if e.salvando.is_some() && self.doc.len() <= ARQUIVO_PEQUENO {
            return Some(INTERVALO_PROCURANDO);
        }
        let buscar = e.mudou_em.is_some() && self.busca.padrao.is_some();
        (e.salvando.is_some() || buscar).then_some(INTERVALO_TRABALHANDO)
    }

    pub(super) fn salvando_em(&self) -> Option<u32> {
        let (s, _) = self.edicao.as_ref()?.salvando.as_ref()?;
        Some(porcento(s.progresso()))
    }

    /// Recomeça a busca depois que alguém para de digitar.
    pub(super) fn buscar_no_que_mudou(&mut self) {
        let Some(e) = &mut self.edicao else {
            return;
        };
        if self.busca.padrao.is_some() && e.mudou_em.is_some_and(|t| t.elapsed() > ESPERA_DA_BUSCA)
        {
            e.mudou_em = None;
            self.doc.atualizar_busca();
        }
    }

    /// O texto a copiar ainda é o que estava na tela.
    pub(super) fn pode_copiar(&mut self) -> bool {
        let escrito = self.edicao.as_ref().map(|e| e.copiado.clone());
        let escrito = escrito.filter(|f| !f.is_empty());
        escrito.is_some_and(|f| self.doc.so_o_que_foi_escrito(&f)) || !self.e_outro_texto()
    }

    /// Uma cópia que não vem do cursor. `false` se um recorte ainda usa a cópia.
    pub(super) fn copiar_da_tela(&mut self) -> bool {
        self.edicao.as_mut().is_none_or(|e| {
            if !e.recortando {
                e.copiado = 0..0;
            }
            !e.recortando
        })
    }

    fn comandar(&mut self, c: Comando) -> Result<(), String> {
        let Some(e) = &self.edicao else {
            return Ok(());
        };
        let cursor = e.cursor;
        if c.muda() {
            if e.fechado {
                return Err("O arquivo foi salvo. Recarregue para continuar editando.".into());
            }
            if self.doc.filter_status().is_some() {
                return Err("Limpe os filtros para editar.".into());
            }
        }
        match c {
            Comando::Escrever(t) => {
                let f = self.doc.escrever(cursor, &t, Modo::Digitar)?;
                self.mudou(f)
            }
            Comando::Colar(t) => {
                let f = self.doc.escrever(cursor, &t, Modo::Unico)?;
                self.mudou(f)
            }
            Comando::Apagar(passo) => {
                let f = self.doc.apagar(cursor, passo)?;
                self.mudou(f)
            }
            Comando::Desfazer => match self.doc.desfazer() {
                Some(f) => self.mudou(f),
                None => Ok(()),
            },
            Comando::Refazer => match self.doc.refazer() {
                Some(f) => self.mudou(f),
                None => Ok(()),
            },
            Comando::Copiar => self.copiar(false),
            Comando::Recortar => self.copiar(true),
            Comando::Andar { como, estende } => {
                self.doc.separar_mudancas();
                self.andar(como, estende).map_err(ao_ler)
            }
            Comando::Selecionar(m) => {
                self.doc.separar_mudancas();
                self.selecionar(m)
            }
            Comando::SelecionarTudo => {
                self.doc.separar_mudancas();
                let ponta = |d| self.doc.andar(0, Passo::Texto(d)).map_err(ao_ler);
                let (ancora, foco) = (ponta(Direcao::Antes)?, ponta(Direcao::Depois)?);
                self.por_cursor(Cursor { ancora, foco });
                Ok(())
            }
            Comando::Salvar | Comando::SalvarComo(_) | Comando::Confirmar => Ok(()),
        }
    }

    fn por_cursor(&mut self, c: Cursor) {
        if let Some(e) = &mut self.edicao {
            e.cursor = c;
            e.coluna = None;
        }
    }

    /// Quem foi a uma linha espera escrever nela.
    pub(super) fn levar_o_cursor(&mut self, linha: u64) {
        if self.editando() {
            self.doc.separar_mudancas();
            self.por_cursor(Cursor::em(linha));
        }
    }

    /// Corrige tudo o que guarda um lugar do texto.
    fn mudou(&mut self, f: Feito) -> Result<(), String> {
        let topo = self.viewer.offset(&self.doc).map_err(ao_ler)?;
        self.revisao += 1;
        self.atual = self.atual.map(|p| f.mover(p));
        self.visto = self.doc.len();
        self.por_cursor(f.cursor);
        if let Some(e) = &mut self.edicao {
            e.mudou_em = Some(Instant::now());
            e.mudancas.push_back((self.revisao, f));
            if e.mudancas.len() > MUDANCAS_LEMBRADAS {
                e.mudancas.pop_front();
            }
            if matches!(e.estado.as_deref(), Some(Salvar::Pronto { .. })) {
                e.estado = None;
            }
        }
        self.viewer
            .mudar(&self.doc, f.mover(topo))
            .and_then(|()| self.mostrar_cursor())
            .map_err(ao_ler)
    }

    fn mostrar_cursor(&mut self) -> io::Result<()> {
        if let Some(e) = &mut self.edicao {
            e.rolar += 1;
            let linha = self.doc.ponto(e.cursor.foco)?.linha;
            self.viewer.alcancar(&self.doc, linha)?;
        }
        Ok(())
    }

    fn andar(&mut self, como: Andada, estende: bool) -> io::Result<()> {
        let Some(e) = &self.edicao else {
            return Ok(());
        };
        let (antes, mut coluna) = (e.cursor, None);
        let selecao = antes.faixa();
        let foco = match como {
            // Sem estender, a seleção vira o cursor em uma das pontas dela.
            Andada::Passo(Passo::Caractere(d)) if !estende && !selecao.is_empty() => match d {
                Direcao::Antes => selecao.start,
                Direcao::Depois => selecao.end,
            },
            Andada::Passo(p) => self.doc.andar(antes.foco, p)?,
            Andada::Linhas(n) | Andada::Paginas(n) => {
                let n = if matches!(como, Andada::Paginas(_)) {
                    let pagina = self.viewer.visiveis().saturating_sub(1).max(1) as i64;
                    let nav = if n < 0 { Nav::PageUp } else { Nav::PageDown };
                    self.viewer.apply(&self.doc, nav)?;
                    n * pagina
                } else {
                    n
                };
                let ponto = self.doc.ponto(antes.foco)?;
                let texto = |linha| -> io::Result<String> {
                    let linha = self.doc.rows(linha, 1)?.pop();
                    Ok(linha.map(|l| l.text).unwrap_or_default())
                };
                let c = match e.coluna {
                    Some(c) => c,
                    None => coluna_do_caractere(&texto(ponto.linha)?, ponto.caractere),
                };
                coluna = Some(c);
                let linha = self.doc.move_by(ponto.linha, n)?;
                let caractere = caractere_na_coluna(&texto(linha)?, c);
                let pos = self.doc.posicao(Ponto { linha, caractere })?;
                // O fim de uma parte de uma linha longa já seria a parte seguinte.
                let fim = Passo::Linha(Direcao::Depois);
                pos.min(self.doc.andar(linha, fim)?)
            }
        };
        let ancora = if estende { antes.ancora } else { foco };
        if let Some(e) = &mut self.edicao {
            e.cursor = Cursor { ancora, foco };
            e.coluna = coluna;
        }
        self.mostrar_cursor()
    }

    fn selecionar(&mut self, m: Marcado) -> Result<(), String> {
        let atual = self.versao();
        let mesmo = Versao {
            revisao: atual.revisao,
            ..m.versao
        };
        let Some(e) = self.edicao.as_ref().filter(|_| mesmo == atual) else {
            return Ok(());
        };
        // Quem clicou via uma tela de antes das últimas mudanças.
        let faltam = atual.revisao - m.versao.revisao.min(atual.revisao);
        if faltam > e.mudancas.len() as u64 {
            return Ok(());
        }
        let depois = e.mudancas.iter().filter(|(r, _)| *r > m.versao.revisao);
        let feitos: Vec<Feito> = depois.map(|(_, f)| *f).collect();
        let mover = |p: u64| feitos.iter().fold(p, |p, f| f.mover(p));
        let lugar = |p: Ponto| {
            let linha = mover(p.linha);
            self.doc.posicao(Ponto { linha, ..p }).map_err(ao_ler)
        };
        let f = m.faixa;
        let faixa = if f.linhas_inteiras {
            let (de, ate) = (mover(f.de.linha), mover(f.ate.linha));
            let linhas = self.doc.linhas_inteiras(de, ate).map_err(ao_ler)?;
            linhas.ok_or("Esta linha é longa demais para ser selecionada inteira.")?
        } else {
            let de = lugar(f.de)?;
            de..lugar(f.ate)?.max(de)
        };
        self.por_cursor(if m.ao_contrario {
            Cursor {
                ancora: faixa.end,
                foco: faixa.start,
            }
        } else {
            Cursor {
                ancora: faixa.start,
                foco: faixa.end,
            }
        });
        Ok(())
    }

    fn copiar(&mut self, recortar: bool) -> Result<(), String> {
        let Some(e) = &mut self.edicao else {
            return Ok(());
        };
        let faixa = e.cursor.faixa();
        if faixa.is_empty() {
            return Ok(());
        }
        e.copiado = faixa.clone();
        if !self.pode_copiar() {
            return Err(
                "Parte da seleção não existe mais no arquivo do disco. Selecione só o que você \
                 escreveu. Nada foi copiado."
                    .into(),
            );
        }
        let ponto = |p| self.doc.ponto(p).map_err(ao_ler);
        let (de, ate) = (ponto(faixa.start)?, ponto(faixa.end)?);
        self.doc.copiar(Faixa {
            de,
            ate,
            linhas_inteiras: false,
        });
        if let Some(e) = &mut self.edicao {
            e.recortando = recortar;
        }
        Ok(())
    }

    /// A cópia terminou; com `chegou`, o texto está na área de transferência.
    pub(super) fn terminar_recorte(&mut self, chegou: bool) -> Result<(), String> {
        let recortando = self.edicao.as_mut();
        let recortando = recortando.is_some_and(|e| std::mem::take(&mut e.recortando));
        if !recortando || !chegou {
            return Ok(());
        }
        // Nada mais mudou o texto: os comandos esperaram.
        let cursor = self.edicao.as_ref().map(|e| e.cursor);
        let Some(cursor) = cursor.filter(|c| !c.faixa().is_empty()) else {
            return Ok(());
        };
        let f = self.doc.escrever(cursor, "", Modo::Unico)?;
        self.mudou(f)
    }

    /// Troca o documento pelo arquivo que acabou de ser salvo.
    fn continuar_no_salvo(&mut self, mut novo: Document, salvo: &Salvo) -> Result<bool, String> {
        let levou = novo.continuar_edicao(&self.doc, salvo)?;
        let topo = self.viewer.offset(&self.doc).map_err(ao_ler)?;
        if self.doc.em_rede() && self.doc.indexando() {
            novo.resume_indexing();
        }
        self.codificacao = Some(novo.encoding());
        self.doc = novo;
        self.trocado = false;
        self.outro_texto = false;
        self.mudou = false;
        self.conferindo = None;
        self.conferido = None;
        self.visto = self.doc.len();
        if let Some(e) = &mut self.edicao {
            e.novas_no_disco = 0;
            e.mudou_em = None;
        }
        if !levou {
            // O arquivo pode ser outro: um lugar guardado pode não existir.
            let linha = self.doc.snap(topo.min(self.doc.len())).map_err(ao_ler)?;
            self.por_cursor(Cursor::em(linha));
        }
        self.refazer_termos(topo.min(self.doc.len()))
            .map_err(ao_ler)?;
        Ok(levou)
    }
}

impl<A: Fn(&Path) -> io::Result<Conteudo>, F: Fn()> Trabalho<A, F> {
    pub(super) fn permitir_edicao(&mut self, marcado: Option<Marcado>) -> io::Result<()> {
        let Some(a) = &mut self.aberto else {
            return Ok(());
        };
        let r = a.permitir_edicao(marcado)?;
        self.avisar_na_tela(r.err());
        Ok(())
    }

    pub(super) fn encerrar_edicao(&mut self) -> io::Result<()> {
        let Some(a) = &mut self.aberto else {
            return Ok(());
        };
        let r = a.encerrar_edicao();
        self.avisar_na_tela(None);
        r
    }

    /// Nunca devolve um erro: os comandos seguintes ainda precisam ser atendidos.
    pub(super) fn comandar(&mut self, c: Comando, seq: u64) {
        let Some(a) = &mut self.aberto else {
            return;
        };
        let pequeno = a.doc.len() <= ARQUIVO_PEQUENO;
        let Some(e) = &mut a.edicao else {
            return;
        };
        if e.recortando || e.salvando.is_some() && pequeno {
            e.fila.push_back((c, seq));
            return;
        }
        e.seq = seq;
        let muda = c.muda();
        let r = if muda && e.salvando.is_some() {
            Err("Espere o arquivo terminar de ser salvo para continuar editando.".into())
        } else {
            match c {
                Comando::Salvar => {
                    self.salvar();
                    return;
                }
                Comando::SalvarComo(caminho) => {
                    self.salvar_como(&caminho);
                    return;
                }
                Comando::Confirmar => {
                    self.confirmar_salvar();
                    return;
                }
                c => a.comandar(c),
            }
        };
        // Um aviso antigo sobre a edição sai quando ela volta a funcionar.
        if r.is_err() || muda {
            self.avisar_na_tela(r.err());
        }
    }

    /// Atende o que esperava, até algo precisar esperar de novo.
    fn esvaziar_fila(&mut self) {
        loop {
            let e = self.aberto.as_mut().and_then(|a| a.edicao.as_mut());
            let Some(e) = e.filter(|e| !e.recortando && e.salvando.is_none()) else {
                return;
            };
            let Some((c, seq)) = e.fila.pop_front() else {
                return;
            };
            self.comandar(c, seq);
        }
    }

    pub(super) fn terminar_recorte(&mut self, chegou: bool) {
        if let Some(a) = &mut self.aberto
            && let Err(e) = a.terminar_recorte(chegou)
        {
            self.avisar_na_tela(Some(e));
        }
        self.esvaziar_fila();
    }

    fn salvar(&mut self) {
        let Some(a) = &mut self.aberto else {
            return;
        };
        let modificado = a.resumo_da_edicao().is_some_and(|r| r.modificado);
        if let Some(e) = &mut a.edicao
            && e.salvando.is_none()
        {
            if modificado {
                self.iniciar(Alvo::Original(Aceito::default()), None);
            } else {
                let texto = "Não há alterações para salvar.".into();
                e.estado = Some(Arc::new(Salvar::Pronto {
                    texto,
                    atencao: false,
                }));
            }
        }
    }

    fn salvar_como(&mut self, caminho: &Path) {
        let Some(a) = &mut self.aberto else {
            return;
        };
        let absoluto = |p: &Path| {
            let p = std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
            p.to_string_lossy().to_lowercase()
        };
        if absoluto(caminho) == absoluto(&a.caminho) {
            return self.salvar();
        }
        let Some(e) = &mut a.edicao else {
            return;
        };
        if e.salvando.is_some() {
            return;
        }
        let alvo = Alvo::Outro(caminho.to_owned());
        match Destino::novo(caminho) {
            Err(texto) => {
                e.estado = Some(Arc::new(Salvar::Erro {
                    texto: format!("O arquivo não foi salvo. {texto}"),
                    outro_nome: true,
                }));
            }
            Ok(d) if d.substitui() => {
                let nome = so_o_nome(caminho);
                e.a_confirmar = Some((alvo, Some(d)));
                e.estado = Some(Arc::new(Salvar::Confirmar {
                    texto: format!("{nome} já existe e será substituído."),
                    botao: "Substituir",
                }));
            }
            Ok(d) => self.iniciar(alvo, Some(d)),
        }
    }

    fn iniciar(&mut self, alvo: Alvo, destino: Option<Destino>) {
        let Some(a) = &mut self.aberto else {
            return;
        };
        let salvando = match (&alvo, destino) {
            (Alvo::Original(aceito), _) => a.doc.salvar(*aceito),
            (Alvo::Outro(_), Some(d)) => a.doc.salvar_como(d),
            (Alvo::Outro(_), None) => None,
        };
        let Some((e, salvando)) = a.edicao.as_mut().zip(salvando) else {
            return;
        };
        e.a_confirmar = None;
        e.estado = None;
        e.salvando = Some((salvando, alvo));
    }

    pub(super) fn confirmar_salvar(&mut self) {
        let Some(e) = self.aberto.as_mut().and_then(|a| a.edicao.as_mut()) else {
            return;
        };
        if e.recortando {
            // O recorte ainda vai mudar o texto.
            let seq = e.fila.back().map_or(e.seq, |(_, seq)| *seq);
            e.fila.push_back((Comando::Confirmar, seq));
        } else if let Some((alvo, destino)) = e.a_confirmar.take() {
            self.iniciar(alvo, destino);
        }
    }

    pub(super) fn cancelar_salvar(&mut self) {
        let e = self.aberto.as_mut().and_then(|a| a.edicao.as_mut());
        let Some(e) = e else {
            return;
        };
        if let Some((s, _)) = &e.salvando {
            s.cancelar(); // o resultado vem em seguida, e ainda pode ser "salvo"
        } else {
            e.a_confirmar = None;
            e.estado = None;
        }
    }

    /// Devolve `true` se há novidade para mostrar.
    pub(super) fn acompanhar_salvar(&mut self) -> bool {
        let Some(a) = &mut self.aberto else {
            return false;
        };
        let caminho = a.caminho.clone();
        let Some(e) = &mut a.edicao else {
            return false;
        };
        let Some((s, alvo)) = &e.salvando else {
            return false;
        };
        let resultado = s.resultado();
        if resultado.is_none() {
            let nome = match alvo {
                Alvo::Original(_) => so_o_nome(&caminho),
                Alvo::Outro(c) => so_o_nome(c),
            };
            let agora = Salvar::Andando {
                nome,
                feito: porcento(s.progresso()),
                terminando: s.terminando(),
                conferindo: s.conferindo(),
            };
            let mudou = e.estado.as_deref() != Some(&agora);
            e.estado = Some(Arc::new(agora));
            return mudou;
        }
        let alvo = e.salvando.take().map(|(_, alvo)| alvo);
        let estado = match (resultado, alvo) {
            (Some(Salvamento::Pronto(salvo)), Some(alvo)) => self.salvou(&salvo, &alvo),
            (Some(Salvamento::Confirmar(d)), Some(Alvo::Original(mut aceito))) => {
                let texto = match d {
                    Duvida::Cresceu(n) => {
                        aceito.cresceu = true;
                        format!(
                            "Outro programa acrescentou {} a este arquivo depois que a edição \
                             começou. Se você salvar, essas linhas continuam no fim. O programa \
                             que grava o log precisa abrir o arquivo de novo para não perder o \
                             que escrever depois.",
                            tamanho_legivel(n)
                        )
                    }
                    Duvida::Alterado(m) => {
                        aceito.alterado = Some(m);
                        "Outro programa gravou neste arquivo depois que a edição começou. Se você \
                         salvar, o que ele mudou pode se perder."
                            .into()
                    }
                };
                e.a_confirmar = Some((Alvo::Original(aceito), None));
                Salvar::Confirmar {
                    texto,
                    botao: "Salvar mesmo assim",
                }
            }
            (Some(Salvamento::Erro { motivo, outro_nome }), _) => Salvar::Erro {
                texto: format!("O arquivo não foi salvo. {motivo}"),
                outro_nome,
            },
            _ => Salvar::Pronto {
                texto: "Salvamento cancelado. O arquivo do disco não mudou, e as suas alterações \
                        continuam aqui."
                    .into(),
                atencao: true,
            },
        };
        let e = self.aberto.as_mut().and_then(|a| a.edicao.as_mut());
        if let Some(e) = e {
            e.estado = Some(Arc::new(estado));
        }
        self.esvaziar_fila();
        true
    }

    /// A edição continua no arquivo que foi gravado.
    fn salvou(&mut self, salvo: &Salvo, alvo: &Alvo) -> Salvar {
        let Some(a) = &mut self.aberto else {
            return Salvar::Pronto {
                texto: String::new(),
                atencao: false,
            };
        };
        let mut avisos = Vec::new();
        if let Alvo::Outro(caminho) = alvo {
            a.caminho.clone_from(caminho);
            let novas = a.edicao.as_ref().map_or(0, |e| e.novas_no_disco);
            if novas > 0 {
                avisos.push(format!(
                    "Os {} que outro programa acrescentou ao original não estão no arquivo novo.",
                    tamanho_legivel(novas)
                ));
            }
        }
        if salvo.acrescentados > 0 {
            avisos.push(format!(
                "Os {} que outro programa acrescentou ficaram no fim.",
                tamanho_legivel(salvo.acrescentados)
            ));
        }
        if salvo.perdidos > 0 {
            avisos.push(format!(
                "Outro programa escreveu {} no instante em que o arquivo foi trocado, e não deu \
                 para guardar.",
                tamanho_legivel(salvo.perdidos)
            ));
        }
        if let Some(sobra) = &salvo.sobra {
            avisos.push(format!(
                "Uma cópia do original ficou ao lado, com o nome {}.",
                so_o_nome(sobra)
            ));
        }
        let mut tentativas = 0;
        let novo = loop {
            match (self.abrir)(&a.caminho) {
                Ok(Conteudo::Texto(d)) => break Ok(*d),
                Ok(Conteudo::Lista(_)) => break Err("agora ele parece um pacote".into()),
                Err(e) if tentativas == TENTATIVAS_DE_ABRIR => break Err(e.to_string()),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
            tentativas += 1;
        };
        match novo.and_then(|d| a.continuar_no_salvo(d, salvo)) {
            Ok(true) => {}
            Ok(false) => avisos.push("Não dá mais para desfazer o que veio antes.".into()),
            Err(e) => {
                if let Some(e) = &mut a.edicao {
                    e.fechado = true;
                }
                a.trocado = true;
                a.mudou = true;
                return Salvar::Erro {
                    texto: format!(
                        "O arquivo foi salvo, mas não abriu de novo: {e}. Recarregue para \
                         continuar."
                    ),
                    outro_nome: false,
                };
            }
        }
        let texto = format!("{} foi salvo.", so_o_nome(&a.caminho));
        Salvar::Pronto {
            atencao: !avisos.is_empty(),
            texto: std::iter::once(texto)
                .chain(avisos)
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    /// O que a tela mostra do salvamento e da edição.
    pub(super) fn mostrar_edicao(&self) {
        let a = self.aberto.as_ref();
        let resumo = a.and_then(Aberto::resumo_da_edicao);
        let salvar = a.and_then(|a| a.edicao.as_ref()?.estado.clone());
        let mut tela = travar(&self.tela);
        tela.edicao = resumo;
        tela.salvar = salvar;
    }
}

#[cfg(test)]
mod testes;
