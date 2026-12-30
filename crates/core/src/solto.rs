//! Um arquivo da rede que não fica preso enquanto ninguém o lê.
//!
//! O Windows guarda o tamanho de um arquivo da rede enquanto algum programa deste computador o
//! mantém aberto, e por uns 10 segundos depois. Se o servidor não avisa do que ele mesmo grava,
//! o arquivo parece parado para todos: para nós, para um F5 e para o Explorador. A saída é fechar,
//! esperar e abrir de novo.

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::source::{ByteSource, Identidade};

/// O que `abrir` devolve: o arquivo e, se der para saber, qual ele é.
pub type Abertura = (Arc<dyn ByteSource>, Option<Identidade>);
type Abrir = Box<dyn Fn() -> io::Result<Abertura> + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub struct Tempos {
    /// Sem leituras por este tempo, o arquivo é fechado.
    pub ocio: Duration,
    /// Quanto ficar com ele fechado até o Windows esquecer o tamanho.
    pub esfriar: Duration,
    /// Ao vivo, quanto esperar por novidades com o arquivo aberto antes de fechar para conferir.
    pub paciencia: Duration,
    /// O mesmo, depois de ver que este servidor avisa do que grava.
    pub confianca: Duration,
}

impl Default for Tempos {
    fn default() -> Self {
        Self {
            ocio: Duration::from_secs(3),
            esfriar: Duration::from_secs(15),
            paciencia: Duration::from_secs(5),
            confianca: Duration::from_secs(60),
        }
    }
}

/// Quantas vezes o crescimento pode só aparecer depois de fechar até deixar de confiar. Uma pode
/// ser coincidência: a linha chegou enquanto o arquivo estava fechado.
const COINCIDENCIAS: u32 = 2;
/// Quantas vezes o tempo de esfriar esperar, se alguém não para de ler o arquivo.
const SEM_SOSSEGO: u32 = 6;
const PASSO_DA_ESPERA: Duration = Duration::from_millis(20);

struct Estado {
    /// Um acesso para a tela e outro para as varreduras.
    abertos: [Option<Arc<dyn ByteSource>>; 2],
    segurado: usize,
    uso: Instant,
    fechado: Option<Instant>,
    /// O último tamanho visto.
    tamanho: u64,
    /// O tamanho mudou com o arquivo aberto: o servidor avisa do que grava.
    confiavel: bool,
    so_ao_reabrir: u32,
    /// Uma conferência abriu o arquivo só para olhar.
    olhando: usize,
    /// Alguém precisa do arquivo fechado, mesmo que ele esteja segurado.
    esfriando: bool,
}

pub(crate) struct Soltavel {
    abrir: Abrir,
    identidade: Option<Identidade>,
    /// Os primeiros bytes, para não confundir com outro arquivo ao abrir de novo.
    comeco: Vec<u8>,
    tempos: Tempos,
    estado: Mutex<Estado>,
}

/// O arquivo como está no servidor, sem nada guardado de antes.
pub(crate) struct Visto {
    pub fonte: Arc<dyn ByteSource>,
    pub mesmo: bool,
}

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn ler_comeco(fonte: &dyn ByteSource, n: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0; n];
    let mut lidos = 0;
    while lidos < n {
        match fonte.read_at(lidos as u64, &mut buf[lidos..])? {
            0 => break,
            k => lidos += k,
        }
    }
    buf.truncate(lidos);
    Ok(buf)
}

impl Soltavel {
    /// Lê os primeiros `comeco` bytes e deixa os dois acessos abertos.
    pub fn novo(abrir: Abrir, comeco: usize, tempos: Tempos) -> io::Result<Arc<Self>> {
        let (tela, identidade) = abrir()?;
        let comeco = ler_comeco(&*tela, comeco)?;
        let tamanho = tela.len()?;
        // O caminho pode ter sido trocado nesse meio-tempo; o outro acesso abre quando precisar.
        let fundo = abrir().ok().filter(|(_, i)| *i == identidade);
        let estado = Mutex::new(Estado {
            abertos: [Some(tela), fundo.map(|(f, _)| f)],
            segurado: 0,
            uso: Instant::now(),
            fechado: None,
            tamanho,
            confiavel: false,
            so_ao_reabrir: 0,
            olhando: 0,
            esfriando: false,
        });
        Ok(Arc::new(Self {
            abrir,
            identidade,
            comeco,
            tempos,
            estado,
        }))
    }

    pub fn do_caminho(caminho: &Path, comeco: usize) -> io::Result<Arc<Self>> {
        let caminho = caminho.to_owned();
        let abrir = move || {
            let f = crate::source::FileSource::open_da_rede(&caminho)?;
            let identidade = f.identidade().ok();
            Ok((Arc::new(f) as Arc<dyn ByteSource>, identidade))
        };
        Self::novo(Box::new(abrir), comeco, Tempos::default())
    }

    pub fn identidade(&self) -> Option<Identidade> {
        self.identidade
    }

    pub fn comeco(&self) -> &[u8] {
        &self.comeco
    }

    pub fn acessos(self: &Arc<Self>) -> [Arc<dyn ByteSource>; 2] {
        [0, 1].map(|lado| {
            let dono = self.clone();
            Arc::new(Acesso { dono, lado }) as Arc<dyn ByteSource>
        })
    }

    /// Abre de novo, se preciso, conferindo se ainda é o mesmo arquivo.
    fn acesso(&self, lado: usize) -> io::Result<Arc<dyn ByteSource>> {
        let mut e = travar(&self.estado);
        e.uso = Instant::now();
        if let Some(f) = &e.abertos[lado] {
            return Ok(f.clone());
        }
        let (f, identidade) = (self.abrir)()?;
        if identidade != self.identidade || ler_comeco(&*f, self.comeco.len())? != self.comeco {
            return Err(io::Error::other(
                "o arquivo foi trocado ou reescrito na rede. Recarregue para ver o novo",
            ));
        }
        // O que mudou com o arquivo fechado não diz nada sobre o servidor.
        e.tamanho = f.len()?;
        e.abertos[lado] = Some(f.clone());
        e.uso = Instant::now();
        Ok(f)
    }

    fn tamanho(&self) -> io::Result<u64> {
        let aberto = {
            let e = travar(&self.estado);
            let Some(f) = e.abertos.iter().flatten().next() else {
                return Ok(e.tamanho);
            };
            f.clone()
        };
        let n = aberto.len()?;
        let mut e = travar(&self.estado);
        if n > e.tamanho && e.abertos.iter().flatten().any(|f| Arc::ptr_eq(f, &aberto)) {
            e.confiavel = true;
            e.so_ao_reabrir = 0;
            e.uso = Instant::now();
        }
        e.tamanho = n;
        Ok(n)
    }

    /// Fecha o arquivo se ele não estiver em uso. Devolve `true` se já dá para conferir: com ele
    /// aberto, ou fechado há tempo bastante para o Windows perguntar ao servidor.
    pub fn descansar(&self, acompanhando: bool) -> bool {
        // Travado: alguém está abrindo o arquivo, e a rede pode demorar.
        let Ok(mut e) = self.estado.try_lock() else {
            return false;
        };
        if e.esfriando {
            return false;
        }
        let em_uso = e.abertos.iter().flatten().any(|f| Arc::strong_count(f) > 1);
        if e.segurado > 0 || em_uso {
            return true;
        }
        if e.abertos.iter().all(Option::is_none) {
            let frio = |t: Instant| t.elapsed() >= self.tempos.esfriar;
            return e.fechado.is_none_or(frio);
        }
        let limite = match (acompanhando, e.confiavel) {
            (false, _) => self.tempos.ocio,
            (true, false) => self.tempos.paciencia,
            (true, true) => self.tempos.confianca,
        };
        if e.uso.elapsed() < limite {
            return true;
        }
        e.abertos = [None, None];
        e.fechado = Some(Instant::now());
        false
    }

    pub fn aberto(&self) -> bool {
        travar(&self.estado).abertos.iter().any(Option::is_some)
    }

    /// Outra abertura agora ainda pode mostrar o tamanho antigo.
    pub fn quente(&self) -> bool {
        let e = travar(&self.estado);
        let aberto = e.abertos.iter().any(Option::is_some);
        let recente = |t: Instant| t.elapsed() < self.tempos.esfriar;
        !e.confiavel && (aberto || e.fechado.is_some_and(recente))
    }

    /// Com o arquivo fechado, abre só para olhar. `None` se ele já está aberto.
    pub fn olhar<T>(&self, ver: impl FnOnce(Visto) -> io::Result<T>) -> Option<io::Result<T>> {
        if self.aberto() {
            return None;
        }
        travar(&self.estado).olhando += 1;
        let r = (self.abrir)().and_then(|(fonte, identidade)| {
            let n = fonte.len()?;
            let mesmo = identidade == self.identidade;
            let mut e = travar(&self.estado);
            if mesmo && n > e.tamanho {
                e.so_ao_reabrir += 1;
                e.confiavel &= e.so_ao_reabrir < COINCIDENCIAS;
            }
            if mesmo {
                e.tamanho = n;
            }
            drop(e);
            ver(Visto { fonte, mesmo })
        });
        // A abertura acima já foi fechada, e o Windows volta a guardar o tamanho.
        let mut e = travar(&self.estado);
        e.olhando -= 1;
        e.fechado = Some(Instant::now());
        drop(e);
        Some(r)
    }

    /// O tamanho muda mesmo com o arquivo aberto.
    pub fn confiavel(&self) -> bool {
        travar(&self.estado).confiavel
    }

    /// Fecha o arquivo e espera o Windows esquecer o tamanho dele. Uma leitura no meio do caminho
    /// recomeça a espera. Devolve `false` se `continuar` desistir ou se não houver sossego.
    pub fn esfriar(&self, continuar: impl Fn() -> bool) -> bool {
        struct Fim<'a>(&'a Soltavel);
        impl Drop for Fim<'_> {
            fn drop(&mut self) {
                travar(&self.0.estado).esfriando = false;
            }
        }
        travar(&self.estado).esfriando = true;
        let _fim = Fim(self);
        let inicio = Instant::now();
        while continuar() && inicio.elapsed() < self.tempos.esfriar * SEM_SOSSEGO {
            {
                let mut e = travar(&self.estado);
                let em_uso = e.abertos.iter().flatten().any(|f| Arc::strong_count(f) > 1);
                if !em_uso && e.abertos.iter().any(Option::is_some) {
                    e.abertos = [None, None];
                    e.fechado = Some(Instant::now());
                }
                let frio = |t: Instant| t.elapsed() >= self.tempos.esfriar;
                if !em_uso && e.olhando == 0 && e.fechado.is_none_or(frio) {
                    return true;
                }
            }
            std::thread::sleep(PASSO_DA_ESPERA);
        }
        false
    }

    /// Volta a abrir o arquivo, que não pode ter sido trocado.
    pub fn reabrir(&self) -> io::Result<()> {
        self.acesso(0)?;
        self.acesso(1).map(drop)
    }

    /// Mantém o arquivo aberto enquanto o resultado existir.
    pub fn segurar(self: &Arc<Self>) -> io::Result<Segura> {
        travar(&self.estado).segurado += 1;
        let segura = Segura(self.clone());
        self.acesso(0)?;
        self.acesso(1)?;
        Ok(segura)
    }
}

pub(crate) struct Segura(Arc<Soltavel>);

impl Drop for Segura {
    fn drop(&mut self) {
        travar(&self.0.estado).segurado -= 1;
    }
}

struct Acesso {
    dono: Arc<Soltavel>,
    lado: usize,
}

impl ByteSource for Acesso {
    /// Com o arquivo fechado, o último tamanho visto.
    fn len(&self) -> io::Result<u64> {
        self.dono.tamanho()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let f = self.dono.acesso(self.lado)?;
        let n = f.read_at(offset, buf);
        travar(&self.dono.estado).uso = Instant::now();
        n
    }

    fn modificado(&self) -> Option<std::time::SystemTime> {
        self.dono.acesso(self.lado).ok()?.modificado()
    }
}

/// Um servidor que não avisa o Windows do que grava, para testes: enquanto alguém mantém o arquivo
/// aberto, e por mais um tempo depois, todos veem o tamanho antigo.
#[derive(Clone)]
pub struct RedeSimulada(Arc<Mutex<Simulado>>);

struct Simulado {
    dados: Vec<u8>,
    identidade: u64,
    guardado: Option<usize>,
    abertos: usize,
    aberturas: usize,
    fechado: Option<Instant>,
    guarda_por: Duration,
    avisa: bool,
}

impl RedeSimulada {
    /// Com `avisa`, é um servidor que funciona como um disco local.
    pub fn nova(texto: &str, guarda_por: Duration, avisa: bool) -> Self {
        Self(Arc::new(Mutex::new(Simulado {
            dados: texto.as_bytes().to_vec(),
            identidade: 1,
            guardado: None,
            abertos: 0,
            aberturas: 0,
            fechado: None,
            guarda_por,
            avisa,
        })))
    }

    pub fn acrescentar(&self, texto: &str) {
        travar(&self.0).dados.extend_from_slice(texto.as_bytes());
    }

    /// Outro arquivo toma o lugar deste.
    pub fn trocar(&self, texto: &str) {
        let mut s = travar(&self.0);
        s.dados = texto.as_bytes().to_vec();
        s.identidade += 1;
        s.guardado = None;
    }

    pub fn abertos(&self) -> usize {
        travar(&self.0).abertos
    }

    pub fn aberturas(&self) -> usize {
        travar(&self.0).aberturas
    }

    pub fn abrir(&self) -> Abertura {
        let mut s = travar(&self.0);
        let quente = s.fechado.is_some_and(|t| t.elapsed() < s.guarda_por);
        if s.abertos == 0 && !quente {
            s.guardado = Some(s.dados.len());
        }
        s.abertos += 1;
        s.aberturas += 1;
        let identidade = Identidade::inventada(s.identidade);
        (Arc::new(FonteSimulada(self.0.clone())), Some(identidade))
    }
}

struct FonteSimulada(Arc<Mutex<Simulado>>);

impl ByteSource for FonteSimulada {
    fn len(&self) -> io::Result<u64> {
        let s = travar(&self.0);
        let guardado = s.guardado.filter(|_| !s.avisa);
        Ok(guardado.unwrap_or(s.dados.len()) as u64)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let fim = self.len()? as usize;
        let s = travar(&self.0);
        let de = (offset as usize).min(fim);
        let n = buf.len().min(fim - de);
        buf[..n].copy_from_slice(&s.dados[de..de + n]);
        Ok(n)
    }
}

impl Drop for FonteSimulada {
    fn drop(&mut self) {
        let mut s = travar(&self.0);
        s.abertos -= 1;
        s.fechado = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    const MS: Duration = Duration::from_millis(1);

    fn tempos() -> Tempos {
        Tempos {
            ocio: 30 * MS,
            esfriar: 150 * MS,
            paciencia: 60 * MS,
            confianca: 400 * MS,
        }
    }

    fn soltavel(s: &RedeSimulada) -> Arc<Soltavel> {
        let s = s.clone();
        Soltavel::novo(Box::new(move || Ok(s.abrir())), 16, tempos()).unwrap()
    }

    fn ate_soltar(a: &Soltavel, s: &RedeSimulada, acompanhando: bool) {
        let t = Instant::now();
        while s.abertos() > 0 {
            a.descansar(acompanhando);
            assert!(t.elapsed() < Duration::from_secs(5));
            std::thread::sleep(5 * MS);
        }
    }

    #[test]
    fn so_confere_depois_que_o_windows_esquece() {
        let s = RedeSimulada::nova("um\n", 100 * MS, false);
        let a = soltavel(&s);
        s.acrescentar("dois\n");
        assert_eq!(a.tamanho().unwrap(), 3);
        ate_soltar(&a, &s, false);
        assert!(!a.descansar(false) && a.quente());
        std::thread::sleep(160 * MS);
        assert!(a.descansar(false) && !a.quente());
        let visto = a.olhar(|v| Ok((v.fonte.len()?, v.mesmo)));
        assert_eq!(visto.unwrap().unwrap(), (8, true));
        assert_eq!(s.abertos(), 0);
        // A própria conferência faz o Windows guardar o tamanho de novo.
        assert!(!a.descansar(false));
    }

    #[test]
    fn segurar_mantem_aberto() {
        let s = RedeSimulada::nova("um\n", 100 * MS, false);
        let a = soltavel(&s);
        ate_soltar(&a, &s, false);
        let segura = a.segurar().unwrap();
        std::thread::sleep(100 * MS);
        assert!(a.descansar(false));
        assert_eq!(s.abertos(), 2);
        drop(segura);
        ate_soltar(&a, &s, false);
    }

    #[test]
    fn duas_novidades_so_ao_reabrir_tiram_a_confianca() {
        let s = RedeSimulada::nova("um\n", MS, true);
        let a = soltavel(&s);
        s.acrescentar("dois\n");
        a.tamanho().unwrap();
        assert!(travar(&a.estado).confiavel);
        for confia in [true, false] {
            ate_soltar(&a, &s, true);
            s.acrescentar("tres\n");
            a.olhar(|_| Ok(())).unwrap().unwrap();
            assert_eq!(travar(&a.estado).confiavel, confia);
            a.acesso(0).unwrap();
        }
    }

    #[test]
    fn abrir_de_novo_exige_o_mesmo_arquivo() {
        let s = RedeSimulada::nova("um\n", MS, false);
        let a = soltavel(&s);
        ate_soltar(&a, &s, false);
        s.trocar("um\n");
        assert!(a.acesso(0).is_err());
        assert_eq!(s.abertos(), 0);
    }

    #[test]
    fn um_arquivo_de_verdade_e_fechado_e_reaberto() {
        let pasta = tempfile::tempdir().unwrap();
        let p = pasta.path().join("a.log");
        std::fs::write(&p, "um\n").unwrap();
        // Só dá para abrir sem compartilhar se ninguém mais o tiver aberto.
        let preso = || {
            use std::os::windows::fs::OpenOptionsExt;
            let mut o = std::fs::OpenOptions::new();
            o.read(true).share_mode(0).open(&p).is_err()
        };
        let d = Document::open_como(&p, true).unwrap();
        assert!(preso());
        std::thread::sleep(Tempos::default().ocio + 50 * MS);
        d.descansar(false);
        assert!(!preso());
        let solto = Soltavel::do_caminho(&p, 4096).unwrap();
        travar(&solto.estado).abertos = [None, None];
        assert!(!preso());
        let mut buf = [0; 8];
        assert_eq!(solto.acessos()[1].read_at(0, &mut buf).unwrap(), 3);
        assert!(preso());
        drop(solto);
        std::fs::rename(&p, pasta.path().join("a.1.log")).unwrap();
        std::fs::write(&p, "outro\n").unwrap();
        assert_eq!(d.conferir().unwrap(), crate::document::Mudanca::Substituido);
    }
}
