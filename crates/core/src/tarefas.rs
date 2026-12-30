//! Varreduras em segundo plano: uma por vez, a mais urgente primeiro.
//!
//! Uma única thread faz os saltos da busca, o filtro, a contagem da busca e o índice de linhas.
//! Em um HD, várias leituras longas ao mesmo tempo seriam muito mais lentas. Só o exame de linhas
//! que já foram lidas pode ser dividido (ver `partes`).

use std::io;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};

use crate::consulta::Padrao;
use crate::contagem::{Contagem, numero_em, posicoes, travar};
use crate::criterio::{Criterios, Filtragem};
use crate::diagnostico;
use crate::encoding::TextEncoding;
use crate::fio::{self, Fio};
use crate::index::LineIndex;
use crate::partes::{Exame, Passo};
use crate::procura::{Procura, procurar};
use crate::source::ByteSource;
use crate::varredura::{Datas, TOLERANCIA, Varredura, sem_pulos};

/// Quanto uma tarefa lê antes de dar a vez a outra.
const PASSO: u64 = 4 << 20;
const PASSO_DO_INDICE: u64 = 1 << 20;
/// Limita a memória de um passo quando todas as linhas são curtas e correspondem.
const ACHADOS_POR_PASSO: usize = 64 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sentido {
    Proxima,
    Anterior,
}

/// Resultado de um salto da busca.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Salto {
    Achou {
        posicao: u64,
        /// A busca passou pelo fim (ou pelo início) do arquivo e continuou.
        deu_a_volta: bool,
    },
    NaoAchou,
    Erro(String),
}

/// Quanto do arquivo um filtro precisa ler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leitura {
    /// A parte do período ainda não foi achada.
    Procurando,
    Tudo,
    /// O resto do arquivo não foi lido, porque os lugares olhados estão em ordem.
    SoOPeriodo,
    /// As datas não estão em ordem, e por isso tudo é lido.
    Desordem,
    /// O fuso das datas muda, e por isso tudo é lido.
    FusoMuda,
}

/// Como chegar ao período de um filtro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Caminho {
    LerTudo,
    /// Olha estes lugares e procura os extremos do período.
    Procurar(u64),
    /// Lê desde o começo e para depois do fim do período.
    PararNoFim,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Andamento {
    pub total: u64,
    /// De 0.0 a 1.0.
    pub progresso: f32,
    pub terminou: bool,
    pub erro: Option<String>,
    pub leitura: Leitura,
    /// O log tem linhas depois do fim do período.
    pub acaba_antes: bool,
}

/// Uma contagem em andamento: a do filtro ou a da busca.
#[derive(Clone)]
pub(crate) struct Alvo {
    id: u64,
    pub(crate) filtragem: Filtragem,
    pub(crate) caminho: Caminho,
    pub(crate) leitura: Leitura,
    /// As datas lidas até `datas_ate`, e as que a procura viu depois do período.
    pub(crate) datas: Option<Datas>,
    pub(crate) datas_ate: u64,
    pub(crate) depois: Option<Datas>,
    pub(crate) contagem: Arc<Mutex<Contagem>>,
    /// Última linha, se foi examinada antes de ter a quebra.
    incompleta: Option<u64>,
    erro: Option<String>,
}

struct Estado {
    conteudo: Range<u64>,
    filtro: Option<Alvo>,
    busca: Option<Alvo>,
    termo_da_busca: Option<Arc<Padrao>>,
    salto: Option<PedidoDeSalto>,
    /// De onde uma próxima sem volta pode continuar quando houver mais conteúdo.
    parou_em: u64,
    resultado: Option<Salto>,
    indexar: bool,
    erro_do_indice: Option<String>,
    ultimo_id: u64,
    encerrar: bool,
}

impl Estado {
    fn novo_alvo(&mut self, filtragem: Filtragem, caminho: Caminho) -> Alvo {
        self.ultimo_id += 1;
        Alvo {
            id: self.ultimo_id,
            filtragem,
            caminho,
            leitura: match caminho {
                Caminho::Procurar(_) => Leitura::Procurando,
                _ => Leitura::Tudo,
            },
            datas: None,
            datas_ate: 0,
            depois: None,
            contagem: Arc::default(),
            incompleta: None,
            erro: None,
        }
    }

    /// A busca só vale nas linhas que passam no filtro.
    fn refazer_busca(&mut self) {
        self.busca = self.termo_da_busca.clone().map(|termo| {
            let filtro = self.filtro.as_ref().map(|f| f.filtragem.clone());
            let mut filtragem = filtro.unwrap_or_default();
            filtragem.criterios.textos.insert(0, termo);
            self.novo_alvo(filtragem, Caminho::LerTudo)
        });
    }

    /// Lê o arquivo inteiro, do começo.
    fn ler_tudo(&mut self, leitura: Leitura) {
        let Some(f) = &self.filtro else {
            return;
        };
        let filtragem = Filtragem {
            criterios: f.filtragem.criterios.clone(),
            ..Filtragem::default()
        };
        let mut alvo = self.novo_alvo(filtragem, Caminho::LerTudo);
        alvo.leitura = leitura;
        self.filtro = Some(alvo);
        self.refazer_busca();
    }

    fn pular(&mut self, pulos: Arc<[Range<u64>]>) {
        if let Some(f) = &mut self.filtro {
            f.filtragem.pulos = pulos;
            f.leitura = Leitura::SoOPeriodo;
        }
        self.refazer_busca();
    }

    /// O que as datas lidas até `ate` mudam no filtro.
    fn considerar_datas(&mut self, ate: u64) {
        let Some(f) = &mut self.filtro else {
            return;
        };
        let registro = f.filtragem.criterios.registro.as_ref();
        let (Some(r), Some(d)) = (registro.filter(|r| r.tem_periodo()), f.datas) else {
            return;
        };
        let motivo = if d.fora_de_ordem {
            Some(Leitura::Desordem)
        } else {
            d.fuso_muda.then_some(Leitura::FusoMuda)
        };
        match (motivo, f.leitura) {
            // O que ficou de fora pode ter linhas do período.
            (Some(m), Leitura::SoOPeriodo) => self.ler_tudo(m),
            (Some(m), _) => f.leitura = m,
            (None, Leitura::Tudo)
                if f.caminho == Caminho::PararNoFim
                    && r.ate.is_some_and(|t| d.maior() > t + TOLERANCIA) =>
            {
                self.pular(Arc::from(vec![Range {
                    start: ate,
                    end: u64::MAX,
                }]));
            }
            _ => {}
        }
    }

    fn alvo(&mut self, id: u64) -> Option<&mut Alvo> {
        let alvos = self.filtro.iter_mut().chain(self.busca.iter_mut());
        alvos.into_iter().find(|a| a.id == id)
    }

    fn andamento(&self, alvo: &Alvo) -> Andamento {
        let c = travar(&alvo.contagem);
        let (feito, fim) = (c.examinado_ate(), self.conteudo.end);
        let ler = |ate: u64| {
            let pulos = &alvo.filtragem.pulos;
            let partes = sem_pulos(0, ate, pulos).into_iter();
            partes.map(|r| r.end - r.start).sum::<u64>()
        };
        let falta = ler(fim) - ler(feito.min(fim));
        let procurando = alvo.leitura == Leitura::Procurando;
        let registro = alvo.filtragem.criterios.registro.as_ref();
        let ultima = Datas::juntar(alvo.datas, alvo.depois);
        Andamento {
            total: c.total(),
            progresso: if procurando {
                0.0
            } else if falta == 0 {
                1.0
            } else {
                (1.0 - falta as f64 / ler(fim) as f64) as f32
            },
            terminou: !procurando && feito >= fim,
            erro: alvo.erro.clone(),
            leitura: alvo.leitura,
            acaba_antes: registro
                .and_then(|r| r.ate)
                .zip(ultima)
                .is_some_and(|(ate, d)| d.maior() > ate),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PedidoDeSalto {
    de: u64,
    sentido: Sentido,
    /// Ao chegar ao fim ou ao início, continua do outro lado.
    com_volta: bool,
}

enum Tarefa {
    Saltar(PedidoDeSalto, Alvo),
    Contar(Alvo),
    /// Acha a parte do arquivo que o período pode ter, olhando estes lugares.
    Procurar(Alvo, u64),
    Indexar,
}

struct Comum {
    fonte: Arc<dyn ByteSource>,
    /// Ler é rápido, e vale a pena examinar em várias threads.
    em_partes: bool,
    enc: TextEncoding,
    indice: Arc<RwLock<LineIndex>>,
    estado: Mutex<Estado>,
    acordar: Condvar,
    /// Interrompe o passo atual, porque surgiu algo mais urgente.
    parar: AtomicBool,
}

/// Dona da thread; ao ser descartada, cancela o que houver e aguarda.
pub struct Tarefas {
    comum: Arc<Comum>,
    thread: Option<Fio>,
}

impl Tarefas {
    /// `conteudo` vai do fim do BOM ao fim do arquivo. `indexar` começa já pela indexação.
    pub fn iniciar(
        fonte: Arc<dyn ByteSource>,
        enc: TextEncoding,
        conteudo: Range<u64>,
        indice: Arc<RwLock<LineIndex>>,
        indexar: bool,
        em_partes: bool,
    ) -> Self {
        let comum = Arc::new(Comum {
            fonte,
            em_partes,
            enc,
            indice,
            estado: Mutex::new(Estado {
                conteudo,
                filtro: None,
                busca: None,
                termo_da_busca: None,
                salto: None,
                parou_em: 0,
                resultado: None,
                indexar,
                erro_do_indice: None,
                ultimo_id: 0,
                encerrar: false,
            }),
            acordar: Condvar::new(),
            parar: AtomicBool::new(false),
        });
        let c = comum.clone();
        let thread = Some(fio::iniciar(move || c.executar()));
        Self { comum, thread }
    }

    /// Altera o estado e interrompe o passo atual, para a mudança valer logo.
    fn mudar(&self, f: impl FnOnce(&mut Estado)) {
        let mut e = travar(&self.comum.estado);
        f(&mut e);
        self.comum.parar.store(true, Ordering::Relaxed);
        self.comum.acordar.notify_one();
    }

    #[cfg(test)]
    pub fn definir_filtro(&self, termo: Option<Arc<Padrao>>) {
        let criterios = Criterios {
            textos: termo.into_iter().collect(),
            registro: None,
        };
        self.filtrar(criterios, Caminho::LerTudo);
    }

    /// Sem critérios, deixa de filtrar.
    pub(crate) fn filtrar(&self, criterios: Criterios, caminho: Caminho) {
        self.mudar(|e| {
            let filtragem = Filtragem {
                criterios,
                ..Filtragem::default()
            };
            let vazios = filtragem.criterios.vazios();
            e.filtro = (!vazios).then(|| e.novo_alvo(filtragem, caminho));
            e.salto = None;
            e.refazer_busca();
        });
    }

    /// Lê também o que o período dispensou.
    pub fn examinar_tudo(&self) {
        self.mudar(|e| e.ler_tudo(Leitura::Tudo));
    }

    pub fn definir_busca(&self, termo: Option<Arc<Padrao>>) {
        self.mudar(|e| {
            e.termo_da_busca = termo;
            e.salto = None;
            e.refazer_busca();
        });
    }

    /// Procura a partir de `de`: a próxima pode começar em `de`; a anterior, só antes.
    pub fn saltar(&self, de: u64, sentido: Sentido) {
        self.pedir_salto(de, sentido, true);
    }

    /// Como `saltar`, mas só até o fim ou o início do conteúdo conhecido até agora.
    pub(crate) fn saltar_sem_volta(&self, de: u64, sentido: Sentido) {
        self.pedir_salto(de, sentido, false);
    }

    fn pedir_salto(&self, de: u64, sentido: Sentido, com_volta: bool) {
        let pedido = PedidoDeSalto {
            de,
            sentido,
            com_volta,
        };
        self.mudar(|e| {
            e.resultado = None;
            e.salto = e.busca.is_some().then_some(pedido);
        });
    }

    /// Onde parou a última próxima sem volta que não achou nada.
    pub(crate) fn parou_em(&self) -> u64 {
        travar(&self.comum.estado).parou_em
    }

    pub fn saltando(&self) -> bool {
        let e = travar(&self.comum.estado);
        e.salto.is_some() || e.resultado.is_some()
    }

    /// Entrega o resultado uma única vez.
    pub fn resultado_do_salto(&self) -> Option<Salto> {
        travar(&self.comum.estado).resultado.take()
    }

    pub fn filtro(&self) -> Option<Andamento> {
        let e = travar(&self.comum.estado);
        e.filtro.as_ref().map(|a| e.andamento(a))
    }

    pub fn busca(&self) -> Option<Andamento> {
        let e = travar(&self.comum.estado);
        e.busca.as_ref().map(|a| e.andamento(a))
    }

    pub(crate) fn alvo_do_filtro(&self) -> Option<Alvo> {
        travar(&self.comum.estado).filtro.clone()
    }

    /// O filtro com a contagem como estão agora, e não como vão ficar.
    pub(crate) fn retrato(&self) -> Option<(Alvo, Contagem)> {
        let e = travar(&self.comum.estado);
        let alvo = e.filtro.clone()?;
        let contagem = travar(&alvo.contagem).clone();
        Some((alvo, contagem))
    }

    /// O filtro terminou antes do fim do arquivo, porque passou do fim do período.
    pub(crate) fn parou_no_fim(&self) -> bool {
        let e = travar(&self.comum.estado);
        parando(&e).is_some_and(|f| f.leitura == Leitura::SoOPeriodo)
    }

    /// Onde está o filtro que para depois do período, se ainda não chegou lá.
    pub(crate) fn falta_para_o_filtro(&self) -> Option<u64> {
        let e = travar(&self.comum.estado);
        let f = parando(&e).filter(|f| f.leitura != Leitura::SoOPeriodo)?;
        Some(travar(&f.contagem).examinado_ate())
    }

    pub fn indexar(&self, sim: bool) {
        self.mudar(|e| {
            e.indexar = sim;
            if sim {
                e.erro_do_indice = None;
            }
        });
    }

    /// A indexação foi pedida e não foi interrompida.
    pub fn indexando(&self) -> bool {
        travar(&self.comum.estado).indexar
    }

    /// Não há nada para fazer até que alguém peça.
    #[cfg(test)]
    pub(crate) fn sem_trabalho(&self) -> bool {
        self.comum.escolher(&travar(&self.comum.estado)).is_none()
    }

    pub fn erro_do_indice(&self) -> Option<String> {
        travar(&self.comum.estado).erro_do_indice.clone()
    }

    /// O arquivo cresceu até `fim`: tudo continua de onde parou.
    ///
    /// `reabrir_indice` só é falso se as linhas são numeradas por outra thread.
    pub fn crescer(&self, fim: u64, reabrir_indice: bool) {
        // Não interrompe o passo atual: em um log que cresce sem parar, ele nunca terminaria.
        let mut guarda = travar(&self.comum.estado);
        let e = &mut *guarda;
        e.conteudo.end = fim;
        e.erro_do_indice = None;
        for alvo in e.filtro.iter_mut().chain(e.busca.iter_mut()) {
            alvo.erro = None;
            // A linha que estava pela metade pode passar a corresponder, ou deixar de.
            if let Some(p) = alvo.incompleta.take() {
                travar(&alvo.contagem).voltar(p);
                alvo.datas_ate = alvo.datas_ate.min(p);
            }
        }
        if reabrir_indice {
            let indice = self.comum.indice.write();
            indice.unwrap_or_else(PoisonError::into_inner).reopen();
        }
        self.comum.acordar.notify_one();
    }
}

fn parando(e: &Estado) -> Option<&Alvo> {
    let filtro = e.filtro.as_ref();
    filtro.filter(|a| a.caminho == Caminho::PararNoFim)
}

impl Drop for Tarefas {
    fn drop(&mut self) {
        self.mudar(|e| e.encerrar = true);
        if let Some(t) = self.thread.take() {
            t.esperar();
        }
    }
}

impl Comum {
    fn executar(&self) {
        while let Some((tarefa, conteudo)) = self.proxima() {
            diagnostico::tarefa(match &tarefa {
                Tarefa::Saltar(..) => "salto",
                Tarefa::Contar(a) if self.e_do_filtro(a) => "filtro",
                Tarefa::Contar(_) => "busca",
                Tarefa::Procurar(..) => "periodo",
                Tarefa::Indexar => "indice",
            });
            match tarefa {
                Tarefa::Saltar(pedido, alvo) => self.saltar(pedido, &alvo, conteudo),
                Tarefa::Contar(alvo) => self.contar(&alvo, conteudo),
                Tarefa::Procurar(alvo, pontos) => self.procurar(&alvo, pontos, conteudo),
                Tarefa::Indexar => self.indexar(&conteudo),
            }
        }
    }

    fn e_do_filtro(&self, alvo: &Alvo) -> bool {
        let e = travar(&self.estado);
        e.filtro.as_ref().is_some_and(|f| f.id == alvo.id)
    }

    /// Espera a próxima tarefa. `None` encerra a thread.
    fn proxima(&self) -> Option<(Tarefa, Range<u64>)> {
        let mut e = travar(&self.estado);
        loop {
            if e.encerrar {
                return None;
            }
            // Pedidos feitos até aqui já estão no estado.
            self.parar.store(false, Ordering::Relaxed);
            if let Some(t) = self.escolher(&e) {
                return Some((t, e.conteudo.clone()));
            }
            e = self.acordar.wait(e).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn escolher(&self, e: &Estado) -> Option<Tarefa> {
        // Um salto que não espera isto leria o arquivo inteiro.
        if let Some(f) = &e.filtro
            && let Caminho::Procurar(pontos) = f.caminho
            && f.leitura == Leitura::Procurando
            && f.erro.is_none()
        {
            return Some(Tarefa::Procurar(f.clone(), pontos));
        }
        if let (Some(pedido), Some(busca)) = (e.salto, &e.busca) {
            return Some(Tarefa::Saltar(pedido, busca.clone()));
        }
        let falta =
            |a: &&Alvo| a.erro.is_none() && travar(&a.contagem).examinado_ate() < e.conteudo.end;
        // Com um erro ao procurar o período, a busca também espera.
        let procurando = |a: &&Alvo| a.leitura != Leitura::Procurando;
        let filtro = e.filtro.as_ref();
        let busca = e
            .busca
            .iter()
            .filter(|_| filtro.is_none_or(|f| procurando(&f)));
        if let Some(a) = filtro.iter().copied().chain(busca).find(falta) {
            return Some(Tarefa::Contar(a.clone()));
        }
        let indice = self.indice.read().unwrap_or_else(PoisonError::into_inner);
        (e.indexar && e.erro_do_indice.is_none() && !indice.is_finished())
            .then_some(Tarefa::Indexar)
    }

    fn com_varredura<T>(
        &self,
        alvo: &Alvo,
        conteudo: Range<u64>,
        f: impl FnOnce(&Varredura) -> T,
    ) -> T {
        let de = alvo.datas_ate;
        alvo.filtragem
            .varrer(&*self.fonte, self.enc, conteudo, de, f)
    }

    fn procurar(&self, alvo: &Alvo, pontos: u64, conteudo: Range<u64>) {
        let Some(registro) = alvo.filtragem.criterios.registro.clone() else {
            return;
        };
        let fim = conteudo.end;
        let r = if fim - conteudo.start <= PASSO {
            Ok(Procura::SemDatas) // ler tudo é mais simples
        } else {
            self.com_varredura(alvo, conteudo, |v| {
                procurar(v, &registro, pontos, &self.parar)
            })
        };
        let mut e = travar(&self.estado);
        let Some(filtro) = e.filtro.as_mut().filter(|f| f.id == alvo.id) else {
            return;
        };
        match r {
            Err(erro) => filtro.erro = Some(erro.to_string()),
            Ok(Procura::Interrompida) => {}
            Ok(Procura::SemDatas) => filtro.leitura = Leitura::Tudo,
            Ok(Procura::Desordem) => filtro.leitura = Leitura::Desordem,
            Ok(Procura::FusoMuda) => filtro.leitura = Leitura::FusoMuda,
            Ok(Procura::Achou(t)) => {
                filtro.depois = t.depois;
                // O que chegar depois de `fim` é lido, e assim se percebe uma desordem.
                e.pular([0..t.faixa.start, t.faixa.end..fim].into());
            }
        }
    }

    fn contar(&self, alvo: &Alvo, conteudo: Range<u64>) {
        let fim = conteudo.end;
        let de = travar(&alvo.contagem).examinado_ate();
        let pulos = &alvo.filtragem.pulos;
        if let Some(i) = pulos.iter().position(|p| p.contains(&de)) {
            self.saltar_pulo(alvo, pulos[i].end.min(fim), i > 0);
            return;
        }
        // Um passo termina onde começa o que não vai ser lido.
        let pulo = pulos.iter().map(|p| p.start).find(|p| *p > de);
        let passo = de.saturating_add(PASSO).min(fim);
        let ate = passo.min(pulo.unwrap_or(passo));
        let exame = Exame {
            filtragem: alvo.filtragem.clone(),
            fonte: self.fonte.clone(),
            enc: self.enc,
            conteudo,
            datas_de: alvo.datas_ate,
            limite: ACHADOS_POR_PASSO,
        };
        // Sem cabeçalhos a conferir, a procura do texto já é quase tão rápida quanto a leitura.
        let com_cabecalho = alvo.filtragem.criterios.registro.is_some();
        let r = if self.em_partes && com_cabecalho && ate - de > PASSO / 4 {
            exame.em_partes(de, ate, &self.parar)
        } else {
            exame.examinar(de, ate, &self.parar)
        };
        let mut e = travar(&self.estado);
        let cresceu = e.conteudo.end != fim;
        let do_filtro = e.filtro.as_ref().is_some_and(|f| f.id == alvo.id);
        let Some(alvo) = e.alvo(alvo.id) else {
            return; // o termo mudou
        };
        match r {
            Err(erro) => alvo.erro = Some(erro.to_string()),
            Ok(p) if p.fim.interrompida => {}
            // A última linha foi lida pela metade e já tem mais conteúdo.
            Ok(p) if cresceu && p.fim.incompleta.is_some() => {}
            Ok(Passo {
                achados,
                ate,
                fim: f,
            }) => {
                let mut c = travar(&alvo.contagem);
                if c.examinado_ate() != de {
                    return; // o arquivo cresceu e a contagem voltou atrás
                }
                achados.into_iter().for_each(|p| c.registrar(p));
                c.avancar(ate);
                drop(c);
                alvo.incompleta = f.incompleta.or(alvo.incompleta);
                alvo.datas = Datas::juntar(alvo.datas, f.datas);
                alvo.datas_ate = alvo.datas_ate.max(ate);
                if do_filtro {
                    e.considerar_datas(ate);
                }
            }
        }
    }

    /// Chega a `ate` sem ler nada. `do_fim` diz que o período ficou para trás.
    fn saltar_pulo(&self, alvo: &Alvo, ate: u64, do_fim: bool) {
        let mut e = travar(&self.estado);
        let Some(alvo) = e.alvo(alvo.id) else {
            return;
        };
        travar(&alvo.contagem).avancar(ate);
        if do_fim {
            alvo.datas = Datas::juntar(alvo.datas, alvo.depois.take());
        }
        alvo.datas_ate = alvo.datas_ate.max(ate);
        e.considerar_datas(ate);
    }

    fn saltar(&self, pedido: PedidoDeSalto, alvo: &Alvo, conteudo: Range<u64>) {
        let PedidoDeSalto { de, sentido, .. } = pedido;
        let mut parou_em = conteudo.end;
        let pronta = travar(&alvo.contagem).examinado_ate() >= conteudo.end;
        let r = self.com_varredura(alvo, conteudo, |v| {
            if pronta {
                parou_em = alvo.incompleta.unwrap_or(parou_em);
                self.saltar_pela_contagem(v, &alvo.contagem, de, sentido)
            } else {
                self.saltar_lendo(v, pedido, &mut parou_em)
            }
        });
        let resultado = match r {
            Ok(Some(Salto::Achou {
                deu_a_volta: true, ..
            })) if !pedido.com_volta => Salto::NaoAchou,
            Ok(Some(s)) => s,
            Ok(None) => return, // interrompido: tenta de novo, se ainda interessar
            Err(e) => Salto::Erro(e.to_string()),
        };
        let mut e = travar(&self.estado);
        let vale = e.salto == Some(pedido) && e.busca.as_ref().map(|b| b.id) == Some(alvo.id);
        if vale {
            e.salto = None;
            e.parou_em = parou_em;
            e.resultado = Some(resultado);
        }
    }

    fn saltar_pela_contagem(
        &self,
        v: &Varredura,
        contagem: &Mutex<Contagem>,
        de: u64,
        sentido: Sentido,
    ) -> io::Result<Option<Salto>> {
        let total = travar(contagem).total();
        let Some(n) = numero_em(v, contagem, de.min(v.conteudo.end))? else {
            return Ok(None);
        };
        if total == 0 {
            return Ok(Some(Salto::NaoAchou));
        }
        let (alvo, deu_a_volta) = match sentido {
            Sentido::Proxima if n < total => (n, false),
            Sentido::Proxima => (0, true),
            Sentido::Anterior if n > 0 => (n - 1, false),
            Sentido::Anterior => (total - 1, true),
        };
        let posicao = posicoes(v, contagem, alvo, 1)?.pop();
        Ok(Some(posicao.map_or(Salto::NaoAchou, |posicao| {
            Salto::Achou {
                posicao,
                deu_a_volta,
            }
        })))
    }

    fn saltar_lendo(
        &self,
        v: &Varredura,
        pedido: PedidoDeSalto,
        parou_em: &mut u64,
    ) -> io::Result<Option<Salto>> {
        let PedidoDeSalto {
            de,
            sentido: s,
            com_volta,
        } = pedido;
        let Range { start, end } = v.conteudo;
        let partes = match s {
            Sentido::Proxima => [de..end, start..de],
            Sentido::Anterior => [start..de, de..end],
        };
        for (parte, deu_a_volta) in partes.into_iter().zip([false, true]) {
            if deu_a_volta && !com_volta {
                break;
            }
            let achado = match s {
                Sentido::Proxima => self.primeira(v, parte, parou_em)?,
                Sentido::Anterior => self.ultima(v, parte)?,
            };
            if let Some(posicao) = achado {
                return Ok(Some(Salto::Achou {
                    posicao,
                    deu_a_volta,
                }));
            }
            if self.parar.load(Ordering::Relaxed) {
                return Ok(None);
            }
        }
        Ok(Some(Salto::NaoAchou))
    }

    fn primeira(
        &self,
        v: &Varredura,
        r: Range<u64>,
        parou_em: &mut u64,
    ) -> io::Result<Option<u64>> {
        let mut achado = None;
        let fim = v.linhas(r.start, r.end, &self.parar, &mut |p| {
            achado = Some(p);
            ControlFlow::Break(())
        })?;
        // A última linha pode estar pela metade e ainda vir a corresponder.
        *parou_em = fim.incompleta.unwrap_or(*parou_em);
        Ok(achado)
    }

    /// De trás para frente, em partes; em cada uma, vale a última linha encontrada.
    fn ultima(&self, v: &Varredura, r: Range<u64>) -> io::Result<Option<u64>> {
        let mut ate = r.end;
        while ate > r.start && !self.parar.load(Ordering::Relaxed) {
            let de = ate.saturating_sub(PASSO).max(r.start);
            let mut achado = None;
            let fim = v.linhas(de, ate, &self.parar, &mut |p| {
                achado = Some(p);
                ControlFlow::Continue(())
            })?;
            if fim.interrompida {
                return Ok(None);
            }
            if achado.is_some() {
                return Ok(achado);
            }
            ate = de;
        }
        Ok(None)
    }

    fn indexar(&self, conteudo: &Range<u64>) {
        let escrever = || self.indice.write().unwrap_or_else(PoisonError::into_inner);
        let pos = {
            let mut i = escrever();
            i.reopen();
            i.indexed_to()
        };
        let n = PASSO_DO_INDICE.min(conteudo.end.saturating_sub(pos));
        let mut buf = vec![0; n as usize];
        let r = self.ler(pos, &mut buf);
        let mut e = travar(&self.estado);
        match r {
            Err(erro) => e.erro_do_indice = Some(erro.to_string()),
            Ok(()) => {
                let mut i = escrever();
                i.feed(&buf);
                if pos + n >= e.conteudo.end {
                    i.finish();
                }
            }
        }
    }

    fn ler(&self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut lidos = 0;
        while lidos < buf.len() {
            match self.fonte.read_at(pos + lidos as u64, &mut buf[lidos..])? {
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
}

#[cfg(test)]
pub(crate) mod testes;
