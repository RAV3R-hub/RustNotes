//! Grava em um arquivo novo as linhas que passam no filtro, com os bytes originais.
//!
//! A extração faz a própria leitura, com o filtro como estava no clique. O que a contagem da tela
//! já examinou só serve para pular o que não tem resultados.

use std::io;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::contagem::{Contagem, travar};
use crate::document::{Conferencia, Mudanca};
use crate::encoding::{TextEncoding, newline_ends};
use crate::fio::{self, Fio};
use crate::gravacao::{Aberto, Destino, EspacoLivre, Gravacao, NaoConcluiu, Pronta};
use crate::pacote::trecho::Trecho;
use crate::partes::{Adiantada, Exame};
use crate::procura::{Procura, procurar};
use crate::solto::Segura;
use crate::source::ByteSource;
use crate::tarefas::{Alvo, Caminho, Leitura};
use crate::varredura::{Datas, TOLERANCIA, sem_pulos};

const PASSO: u64 = 4 << 20;
/// Limita a memória de um passo quando todas as linhas são curtas e correspondem.
const ACHADOS_POR_PASSO: usize = 512 << 10;
/// Par, para não cortar uma unidade de UTF-16.
const PEDACO: usize = 256 << 10;
const INTERVALO_DA_CONFERENCIA: Duration = Duration::from_secs(1);
const INTERVALO_ESPERANDO: Duration = Duration::from_millis(10);

pub(crate) struct Pedido {
    pub fonte: Arc<dyn ByteSource>,
    pub enc: TextEncoding,
    /// Do fim do BOM ao fim do que era conhecido no clique.
    pub conteudo: Range<u64>,
    /// Um texto que ainda pode estar sendo descompactado. Ele é gravado até o fim.
    pub texto: Option<Trecho>,
    pub alvo: Alvo,
    pub contagem: Contagem,
    pub conferencia: Conferencia,
    /// Impede que alguém grave por cima da origem.
    pub _aberto: Option<Arc<Aberto>>,
    /// Um arquivo da rede continua aberto até o fim, mesmo que outro tome o nome dele.
    pub _segura: Option<Segura>,
    /// O pacote está incompleto, e isso já se sabe.
    pub dano: Option<String>,
    pub ao_vivo: bool,
}

/// O que foi gravado, e o que é preciso avisar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resumo {
    pub linhas: u64,
    pub bytes: u64,
    /// A última linha ainda estava sendo escrita.
    pub ultima_de_fora: bool,
    /// O resto do arquivo não foi lido, porque os lugares olhados estão em ordem.
    pub so_o_periodo: bool,
    /// O pacote está danificado, e falta texto.
    pub dano: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extraido {
    Pronto {
        caminho: PathBuf,
        resumo: Resumo,
    },
    /// Tudo foi gravado, mas o nome não pôde ser usado. Ver `Extrato::usar_nome`.
    SemNome {
        motivo: String,
    },
    /// Nenhuma linha passou no filtro, e nenhum arquivo foi criado.
    Vazio,
    Cancelado,
    Erro(String),
}

#[derive(Default)]
struct Comum {
    parar: AtomicBool,
    /// Em milésimos.
    feito: AtomicU64,
    resultado: Mutex<Option<Extraido>>,
    /// À espera de um nome.
    pronta: Mutex<Option<(Pronta, Resumo)>>,
}

/// Uma extração em andamento; ao ser descartada, cancela, aguarda e apaga o que não terminou.
pub struct Extrato {
    comum: Arc<Comum>,
    thread: Option<Fio>,
}

impl Extrato {
    pub(crate) fn iniciar(pedido: Pedido, destino: Destino, livre: EspacoLivre) -> Self {
        let comum = Arc::new(Comum::default());
        let c = comum.clone();
        let thread = Some(fio::iniciar(move || {
            // Sem um resultado, a tela esperaria para sempre.
            let r = catch_unwind(AssertUnwindSafe(|| extrair(&pedido, destino, livre, &c)));
            drop(pedido);
            let r = r.unwrap_or_else(|_| Extraido::Erro("erro interno".into()));
            *travar(&c.resultado) = Some(r);
        }));
        Self { comum, thread }
    }

    /// De 0.0 a 1.0.
    pub fn progresso(&self) -> f32 {
        self.comum.feito.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Não espera. O resultado passa a ser `Cancelado`, se ainda não estiver pronto.
    pub fn cancelar(&self) {
        self.comum.parar.store(true, Ordering::Relaxed);
    }

    /// Entrega o resultado uma única vez.
    pub fn resultado(&self) -> Option<Extraido> {
        travar(&self.comum.resultado).take()
    }

    /// Depois de `SemNome`: dá outro nome, que ainda não exista, ao que já foi gravado.
    pub fn usar_nome(&self, caminho: &Path) -> Extraido {
        let Some((pronta, resumo)) = travar(&self.comum.pronta).take() else {
            return Extraido::Cancelado;
        };
        let destino = Destino::novo(caminho).and_then(|d| {
            let novo = !d.substitui();
            novo.then_some(d)
                .ok_or_else(|| "Já existe um arquivo com esse nome.".into())
        });
        match destino {
            Ok(destino) => self.comum.concluir(pronta.com_destino(destino), resumo),
            Err(motivo) => {
                *travar(&self.comum.pronta) = Some((pronta, resumo));
                Extraido::SemNome { motivo }
            }
        }
    }
}

impl Drop for Extrato {
    fn drop(&mut self) {
        self.cancelar();
        if let Some(t) = self.thread.take() {
            t.esperar();
        }
    }
}

impl Comum {
    fn concluir(&self, pronta: Pronta, resumo: Resumo) -> Extraido {
        match pronta.concluir() {
            Ok(caminho) => Extraido::Pronto { caminho, resumo },
            Err(n) => {
                let NaoConcluiu { pronta, motivo } = *n;
                *travar(&self.pronta) = Some((pronta, resumo));
                Extraido::SemNome { motivo }
            }
        }
    }
}

/// Por que uma extração não termina de uma vez.
enum Parada {
    Cancelada,
    Erro(String),
    /// O que o período dispensou de ler pode ter linhas dele.
    LerTudo,
}

impl From<io::Error> for Parada {
    fn from(e: io::Error) -> Self {
        Self::Erro(if e.kind() == io::ErrorKind::StorageFull {
            "Não há espaço no disco. É preciso que sobre 1 GB livre.".into()
        } else {
            e.to_string()
        })
    }
}

fn extrair(pedido: &Pedido, destino: Destino, livre: EspacoLivre, comum: &Comum) -> Extraido {
    let feito = Gravacao::criar(destino, livre)
        .map_err(Parada::from)
        .and_then(|gravacao| {
            let mut e = Extracao {
                pedido,
                comum,
                gravacao,
                resumo: Resumo {
                    dano: pedido.dano.clone(),
                    ..Resumo::default()
                },
                conferido: Instant::now(),
            };
            e.gravar_tudo()?;
            let resumo = Resumo {
                bytes: e.gravacao.bytes(),
                ..e.resumo
            };
            if resumo.linhas == 0 {
                return Ok(None);
            }
            let pronta = e.gravacao.fechar()?;
            // Descarregar no disco pode ter demorado.
            continuar(comum)?;
            Ok(Some((pronta, resumo)))
        });
    match feito {
        Ok(Some((pronta, resumo))) => comum.concluir(pronta, resumo),
        Ok(None) => Extraido::Vazio,
        Err(Parada::Cancelada) => Extraido::Cancelado,
        Err(Parada::Erro(e)) => Extraido::Erro(e),
        Err(Parada::LerTudo) => unreachable!("já leu tudo"),
    }
}

fn continuar(comum: &Comum) -> Result<(), Parada> {
    if comum.parar.load(Ordering::Relaxed) {
        return Err(Parada::Cancelada);
    }
    Ok(())
}

/// O próximo trecho a ler a partir de `de`, ou onde parar, se não há mais nada antes de `fim`.
fn proximo(
    pulos: &[Range<u64>],
    contagem: &Contagem,
    mut de: u64,
    fim: u64,
    maximo: u64,
) -> Result<Range<u64>, u64> {
    while de < fim {
        if let Some(p) = pulos.iter().find(|p| p.contains(&de)) {
            de = p.end;
            continue;
        }
        let r = contagem.com_resultados(de, maximo);
        if r.start > de {
            de = r.start;
            continue;
        }
        let pulo = pulos.iter().map(|p| p.start).find(|p| *p > de);
        return Ok(de..r.end.min(pulo.unwrap_or(fim)).min(fim));
    }
    Err(de)
}

/// Quanto uma extração vai ler.
pub(crate) fn a_ler(alvo: &Alvo, contagem: &Contagem, conteudo: Range<u64>) -> u64 {
    let mut de = conteudo.start;
    let mut total = 0;
    while let Ok(r) = proximo(&alvo.filtragem.pulos, contagem, de, conteudo.end, u64::MAX) {
        total += r.end - r.start;
        de = r.end;
    }
    total
}

struct Extracao<'a> {
    pedido: &'a Pedido,
    comum: &'a Comum,
    gravacao: Gravacao,
    resumo: Resumo,
    conferido: Instant,
}

impl Extracao<'_> {
    fn gravar_tudo(&mut self) -> Result<(), Parada> {
        let Pedido { alvo, contagem, .. } = self.pedido;
        match self.percorrer(alvo.clone(), contagem) {
            Err(Parada::LerTudo) => {
                self.gravacao.recomecar()?;
                self.resumo.linhas = 0;
                self.resumo.so_o_periodo = false;
                let mut alvo = alvo.clone();
                alvo.filtragem.pulos = Arc::default();
                alvo.caminho = Caminho::LerTudo;
                alvo.leitura = Leitura::Tudo;
                (alvo.datas, alvo.datas_ate, alvo.depois) = (None, 0, None);
                self.percorrer(alvo, &Contagem::new())?;
            }
            r => r?,
        }
        self.conferir()
    }

    fn percorrer(&mut self, mut alvo: Alvo, contagem: &Contagem) -> Result<(), Parada> {
        let inicio = self.pedido.conteudo.start;
        if inicio > 0 {
            let mut bom = vec![0; inicio as usize];
            ler(&*self.pedido.fonte, 0, &mut bom)?;
            self.gravacao.gravar(&bom)?;
        }
        let registro = alvo.filtragem.criterios.registro.clone();
        let periodo = registro.as_ref().filter(|r| r.tem_periodo());
        self.achar_o_periodo(&mut alvo)?;
        let mut de = inicio;
        let mut quer = de + 2 * PASSO;
        loop {
            continuar(self.comum)?;
            if self.conferido.elapsed() > INTERVALO_DA_CONFERENCIA {
                self.conferir()?;
            }
            let (fim, completo) = self.ate_onde(quer)?;
            let r = match proximo(&alvo.filtragem.pulos, contagem, de, fim, PASSO) {
                Ok(r) => r,
                Err(parou) if completo || parou == u64::MAX => break,
                Err(parou) => {
                    de = parou;
                    quer = de.saturating_add(2 * PASSO);
                    continue;
                }
            };
            de = r.start;
            // O período ficou para trás: as datas olhadas depois dele vêm antes das próximas.
            if alvo.filtragem.pulos.get(1).is_some_and(|p| de >= p.end) {
                alvo.datas = Datas::juntar(alvo.datas, alvo.depois.take());
            }
            let exame = Exame {
                filtragem: alvo.filtragem.clone(),
                fonte: self.pedido.fonte.clone(),
                enc: self.pedido.enc,
                conteudo: inicio..fim,
                datas_de: alvo.datas_ate,
                limite: ACHADOS_POR_PASSO,
            };
            let lidos = exame.adiantar(de, r.end, &self.comum.parar)?;
            let lidos = lidos.ok_or(Parada::Cancelada)?;
            let exame = exame.com_fonte(lidos.clone());
            // Conferir cabeçalhos é o que mais demora.
            let mut passo = if registro.is_some() && r.end - de > PASSO / 4 {
                exame.dividir(de, r.end)?
            } else {
                exame.examinar(de, r.end, &self.comum.parar)?
            };
            if let Some(p) = passo.fim.incompleta.filter(|_| !completo) {
                // O resto da linha ainda vai ser descompactado.
                if p <= de {
                    quer = fim.saturating_add(PASSO.max(2 * (fim - de)));
                    continue;
                }
                passo = exame.examinar(de, p, &self.comum.parar)?;
            }
            if passo.fim.interrompida {
                return Err(Parada::Cancelada);
            }
            alvo.datas = Datas::juntar(alvo.datas, passo.fim.datas);
            alvo.datas_ate = alvo.datas_ate.max(passo.ate);
            let passou = self.considerar_datas(&alvo, periodo.and_then(|r| r.ate))?;
            if let Some(p) = passo.fim.incompleta
                && passo.achados.last() == Some(&p)
                && self.ainda_cresce()?
            {
                passo.achados.pop();
                self.resumo.ultima_de_fora = true;
            }
            self.copiar(&passo.achados, &lidos, fim)?;
            de = passo.ate;
            quer = de.saturating_add(2 * PASSO);
            if passou {
                self.resumo.so_o_periodo = true;
                return Ok(());
            }
            self.informar(&alvo, contagem, de, fim, completo);
        }
        alvo.datas = Datas::juntar(alvo.datas, alvo.depois.take());
        self.considerar_datas(&alvo, None)?;
        self.resumo.so_o_periodo = !alvo.filtragem.pulos.is_empty();
        Ok(())
    }

    /// O filtro da tela ainda não tinha achado a parte do período.
    fn achar_o_periodo(&self, alvo: &mut Alvo) -> Result<(), Parada> {
        let conteudo = self.pedido.conteudo.clone();
        let registro = alvo.filtragem.criterios.registro.clone();
        let (Leitura::Procurando, Caminho::Procurar(pontos), Some(registro)) =
            (alvo.leitura, alvo.caminho, registro)
        else {
            return Ok(());
        };
        let fim = conteudo.end;
        if fim - conteudo.start <= PASSO {
            return Ok(());
        }
        let achou =
            alvo.filtragem
                .varrer(&*self.pedido.fonte, self.pedido.enc, conteudo, 0, |v| {
                    procurar(v, &registro, pontos, &self.comum.parar)
                })?;
        match achou {
            Procura::Interrompida => return Err(Parada::Cancelada),
            Procura::Achou(t) => {
                alvo.depois = t.depois;
                alvo.filtragem.pulos = [0..t.faixa.start, t.faixa.end..fim].into();
            }
            Procura::Desordem | Procura::FusoMuda | Procura::SemDatas => {}
        }
        Ok(())
    }

    /// `true` se o período, que acaba em `ate`, já ficou para trás em um texto lido em sequência.
    fn considerar_datas(&self, alvo: &Alvo, ate: Option<i64>) -> Result<bool, Parada> {
        let Some(d) = alvo.datas else {
            return Ok(false);
        };
        if d.fora_de_ordem || d.fuso_muda {
            return if alvo.filtragem.pulos.is_empty() {
                Ok(false)
            } else {
                Err(Parada::LerTudo)
            };
        }
        let passou = ate.is_some_and(|t| d.maior() > t + TOLERANCIA);
        Ok(passou && alvo.caminho == Caminho::PararNoFim)
    }

    /// Até onde o texto pode ser lido, e se isso é tudo. Espera chegar a `quer`.
    fn ate_onde(&mut self, quer: u64) -> Result<(u64, bool), Parada> {
        let conteudo = &self.pedido.conteudo;
        let Some(texto) = &self.pedido.texto else {
            return Ok((conteudo.end, true));
        };
        if !texto.andamento().terminou && texto.feito() < quer {
            texto.pedir(quer);
        }
        loop {
            continuar(self.comum)?;
            let a = texto.andamento();
            let feito = texto.feito().max(conteudo.start);
            if a.terminou {
                self.resumo.dano = a.dano;
                return Ok((feito, true));
            }
            if feito >= quer {
                return Ok((feito, false));
            }
            if let Some(e) = a.erro {
                return Err(Parada::Erro(e));
            }
            if texto.pedido() == 0 {
                texto.pedir(quer); // alguém parou a leitura da tela
            }
            std::thread::sleep(INTERVALO_ESPERANDO);
        }
    }

    /// Uma última linha sem quebra pode estar pela metade.
    fn ainda_cresce(&self) -> io::Result<bool> {
        if self.pedido.texto.is_some() {
            return Ok(false);
        }
        Ok(self.pedido.ao_vivo || self.pedido.fonte.len()? > self.pedido.conteudo.end)
    }

    fn conferir(&mut self) -> Result<(), Parada> {
        self.conferido = Instant::now();
        match self.pedido.conferencia.executar()?.mudanca {
            Mudanca::Encolheu | Mudanca::Reescrito => Err(Parada::Erro(
                "O arquivo de origem foi reescrito durante a gravação.".into(),
            )),
            Mudanca::Nenhuma | Mudanca::Cresceu { .. } | Mudanca::Substituido => Ok(()),
        }
    }

    /// Grava as linhas que começam em `achados`. As que não couberam em `lidos` vêm da fonte.
    fn copiar(&mut self, achados: &[u64], lidos: &Adiantada, fim: u64) -> Result<(), Parada> {
        let lidos_ate = lidos.base + lidos.bytes.len() as u64;
        let trecho = |r: Range<u64>| {
            &lidos.bytes[(r.start - lidos.base) as usize..(r.end - lidos.base) as usize]
        };
        let vazia = lidos.base..lidos.base;
        let mut juntas = vazia.clone();
        for &p in achados {
            let resto = trecho(p..lidos_ate);
            let quebra = newline_ends(resto, p, self.pedido.enc).next();
            let ate = quebra.or((lidos_ate >= fim).then_some(fim));
            if juntas.end != p {
                self.gravacao.gravar(trecho(juntas))?;
                juntas = p..p;
            }
            match ate {
                Some(q) => juntas.end = q,
                None => {
                    self.gravacao.gravar(trecho(juntas))?;
                    juntas = vazia.clone();
                    self.copiar_da_fonte(p, fim)?;
                }
            }
            self.resumo.linhas += 1;
        }
        self.gravacao.gravar(trecho(juntas))?;
        Ok(())
    }

    /// Uma linha que passa do que já foi lido.
    fn copiar_da_fonte(&mut self, mut pos: u64, fim: u64) -> Result<(), Parada> {
        let mut buf = vec![0; PEDACO];
        while pos < fim {
            continuar(self.comum)?;
            let n = (fim - pos).min(PEDACO as u64) as usize;
            ler(&*self.pedido.fonte, pos, &mut buf[..n])?;
            let quebra = newline_ends(&buf[..n], pos, self.pedido.enc).next();
            let uteis = quebra.map_or(n, |q| (q - pos) as usize);
            self.gravacao.gravar(&buf[..uteis])?;
            pos += uteis as u64;
            if quebra.is_some() {
                break;
            }
        }
        Ok(())
    }

    fn informar(&self, alvo: &Alvo, contagem: &Contagem, pos: u64, fim: u64, completo: bool) {
        let feito = if completo && contagem.examinado_ate() >= fim {
            self.resumo.linhas as f64 / contagem.total().max(1) as f64
        } else {
            let falta = |de: u64| {
                let partes = sem_pulos(de, fim, &alvo.filtragem.pulos).into_iter();
                partes.map(|r| r.end - r.start).sum::<u64>() as f64
            };
            let lido = 1.0 - falta(pos) / falta(self.pedido.conteudo.start).max(1.0);
            let texto = self.pedido.texto.as_ref().filter(|_| !completo);
            lido * texto.map_or(1.0, |t| f64::from(t.andamento().progresso))
        };
        let milesimos = (feito * 1000.0) as u64;
        self.comum
            .feito
            .store(milesimos.min(999), Ordering::Relaxed);
    }
}

/// Enche `buf`, ou falha.
fn ler(fonte: &dyn ByteSource, de: u64, buf: &mut [u8]) -> io::Result<()> {
    let mut lidos = 0;
    while lidos < buf.len() {
        match fonte.read_at(de + lidos as u64, &mut buf[lidos..])? {
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "o arquivo ficou menor durante a leitura",
                ));
            }
            n => lidos += n,
        }
    }
    Ok(())
}

#[cfg(test)]
mod testes;
