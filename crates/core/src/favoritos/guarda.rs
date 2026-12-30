//! Guarda os favoritos no disco sem nunca perder os que já existem.
//!
//! Cada mudança trava um arquivo ao lado, relê a lista, aplica só aquela mudança e troca o arquivo
//! inteiro de uma vez. A lista anterior continua no disco.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_WRITE_THROUGH, ReplaceFileW};

use super::lista::{Lista, Mudanca, VERSAO};
use crate::pacote::temporario::nome_sorteado;

/// Nenhuma lista feita à mão chega perto disto.
const MAIOR: u64 = 16 << 20;

/// O que há no disco agora.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lida {
    pub lista: Lista,
    /// Uma mensagem pronta para a tela.
    pub aviso: Option<String>,
    /// O arquivo é de uma versão mais nova do programa: gravar perderia o que ela guardou.
    pub so_leitura: bool,
}

/// Muda quando alguém grava. Ausente se não há arquivo.
pub type Marca = Option<(SystemTime, u64)>;

#[derive(Clone)]
pub struct Guarda {
    pasta: PathBuf,
    /// Quanto esperar por outra janela que está gravando.
    espera: Duration,
}

enum Conteudo {
    Ausente,
    Danificado,
    Bom(Lista),
}

impl Guarda {
    pub fn nova(pasta: PathBuf) -> Self {
        Self {
            pasta,
            espera: Duration::from_secs(5),
        }
    }

    fn atual(&self) -> PathBuf {
        self.pasta.join("favoritos.json")
    }

    fn anterior(&self) -> PathBuf {
        self.pasta.join("favoritos.anterior.json")
    }

    pub fn marca(&self) -> io::Result<Marca> {
        match std::fs::metadata(self.atual()) {
            Ok(m) => Ok(Some((m.modified()?, m.len()))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Não grava nada. Um erro de leitura nunca vira uma lista vazia.
    pub fn ler(&self) -> io::Result<Lida> {
        // Entre as duas leituras, outra janela pode ter trocado o arquivo.
        for _ in 0..3 {
            let achado = self.procurar()?;
            if !matches!(achado.0, Conteudo::Ausente) || self.marca()?.is_none() {
                return Ok(achado.1);
            }
        }
        Err(io::Error::other("o arquivo de favoritos não para de mudar"))
    }

    fn procurar(&self) -> io::Result<(Conteudo, Lida)> {
        let atual = conteudo(&self.atual())?;
        if let Conteudo::Bom(lista) = atual {
            let nova = lista.versao > VERSAO;
            let aviso = nova.then(|| {
                "Os favoritos são de uma versão mais nova do RustNotes. Aqui, não dá para mudá-los."
                    .into()
            });
            let lida = Lida {
                lista: lista.clone(),
                aviso,
                so_leitura: nova,
            };
            return Ok((Conteudo::Bom(lista), lida));
        }
        let danificado = matches!(atual, Conteudo::Danificado);
        let lida = match conteudo(&self.anterior())? {
            Conteudo::Bom(lista) => Lida {
                so_leitura: lista.versao > VERSAO,
                lista,
                aviso: Some(
                    "O arquivo de favoritos estava danificado ou sumiu. Esta é a cópia anterior."
                        .into(),
                ),
            },
            Conteudo::Danificado => Lida {
                aviso: Some("O arquivo de favoritos e a cópia dele estão danificados.".into()),
                ..Lida::default()
            },
            Conteudo::Ausente => Lida {
                aviso: danificado.then(|| "O arquivo de favoritos está danificado.".into()),
                ..Lida::default()
            },
        };
        Ok((atual, lida))
    }

    /// Aplica as mudanças sobre o que está no disco, que outra janela pode ter mudado.
    pub fn mudar(&self, mudancas: &[Mudanca]) -> io::Result<Lida> {
        std::fs::create_dir_all(&self.pasta)?;
        let _trava = self.travar()?;
        let (atual, mut lida) = self.procurar()?;
        if lida.so_leitura {
            return Err(io::Error::other(lida.aviso.unwrap_or_default()));
        }
        let mut mudou = false;
        for m in mudancas {
            mudou |= lida.lista.aplicar(m);
        }
        if !mudou {
            return Ok(lida);
        }
        // Os danificados saem do caminho, mas ficam na pasta para quem quiser recuperá-los.
        if matches!(atual, Conteudo::Danificado) {
            guardar_danificado(&self.atual())?;
        }
        if matches!(conteudo(&self.anterior())?, Conteudo::Danificado) {
            guardar_danificado(&self.anterior())?;
        }
        self.gravar(&lida.lista)?;
        Ok(lida)
    }

    /// Só uma janela muda a lista de cada vez. O Windows solta a trava se o programa cair.
    fn travar(&self) -> io::Result<File> {
        let inicio = Instant::now();
        loop {
            let trava = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(self.pasta.join("favoritos.trava"));
            match trava {
                Err(e) if em_uso(&e) && inicio.elapsed() < self.espera => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) if em_uso(&e) => {
                    return Err(io::Error::other(
                        "outra janela do RustNotes está gravando os favoritos",
                    ));
                }
                r => return r,
            }
        }
    }

    fn gravar(&self, lista: &Lista) -> io::Result<()> {
        let texto = serde_json::to_vec_pretty(lista)?;
        let novo = self
            .pasta
            .join(format!("favoritos-{}.novo", nome_sorteado()));
        let resultado = escrever(&novo, &texto).and_then(|()| self.trocar(&novo));
        if resultado.is_err() {
            // Se a troca parou no meio, a lista ainda está na cópia anterior.
            let _ = std::fs::remove_file(&novo);
        }
        resultado
    }

    fn trocar(&self, novo: &Path) -> io::Result<()> {
        let inicio = Instant::now();
        loop {
            let r = if self.marca()?.is_some() {
                substituir(&self.atual(), novo, &self.anterior())
            } else {
                std::fs::rename(novo, self.atual())
            };
            match r {
                // Um antivírus ou outra janela lendo. Costuma durar pouco.
                Err(e) if em_uso(&e) && inicio.elapsed() < self.espera => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                r => return r,
            }
        }
    }
}

/// Acesso negado também aparece quando alguém está com o arquivo aberto.
fn em_uso(e: &io::Error) -> bool {
    const COMPARTILHAMENTO: i32 = 32;
    const TRAVA: i32 = 33;
    const NAO_REMOVEU: i32 = 1175;
    const NAO_MOVEU: i32 = 1176;
    let codigo = e.raw_os_error();
    let codigos = [COMPARTILHAMENTO, TRAVA, NAO_REMOVEU, NAO_MOVEU];
    codigo.is_some_and(|c| codigos.contains(&c)) || e.kind() == ErrorKind::PermissionDenied
}

fn conteudo(caminho: &Path) -> io::Result<Conteudo> {
    let inicio = Instant::now();
    let bytes = loop {
        match std::fs::metadata(caminho).and_then(|m| {
            if m.len() > MAIOR {
                return Ok(None);
            }
            std::fs::read(caminho).map(Some)
        }) {
            Ok(b) => break b,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Conteudo::Ausente),
            // Outra janela trocando o arquivo neste instante.
            Err(e) if em_uso(&e) && inicio.elapsed() < Duration::from_secs(1) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    };
    let Some(bytes) = bytes else {
        return Ok(Conteudo::Danificado);
    };
    // O Bloco de Notas pode ter posto uma marca no começo.
    let texto = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    if let Ok(mut lista) = serde_json::from_slice::<Lista>(texto) {
        lista.arrumar();
        return Ok(Conteudo::Bom(lista));
    }
    // Uma versão mais nova pode ter mudado os campos: não é um arquivo danificado.
    #[derive(serde::Deserialize)]
    struct SoVersao {
        versao: u32,
    }
    match serde_json::from_slice::<SoVersao>(texto) {
        Ok(v) if v.versao > VERSAO => Ok(Conteudo::Bom(Lista {
            versao: v.versao,
            ..Lista::default()
        })),
        _ => Ok(Conteudo::Danificado),
    }
}

/// Só volta quando os bytes estão no disco e podem ser lidos de novo.
fn escrever(caminho: &Path, texto: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(caminho)?;
    f.write_all(texto)?;
    f.sync_all()?;
    drop(f);
    if std::fs::read(caminho)? != texto {
        return Err(io::Error::other("o disco não guardou o que foi escrito"));
    }
    Ok(())
}

fn guardar_danificado(caminho: &Path) -> io::Result<()> {
    let nome = format!("favoritos-danificado-{}.json", nome_sorteado());
    std::fs::rename(caminho, caminho.with_file_name(nome))
}

fn substituir(atual: &Path, novo: &Path, anterior: &Path) -> io::Result<()> {
    let largo = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
    let (atual, novo, anterior) = (largo(atual), largo(novo), largo(anterior));
    // SAFETY: os três terminam em zero e continuam vivos durante a chamada.
    let ok = unsafe {
        ReplaceFileW(
            atual.as_ptr(),
            novo.as_ptr(),
            anterior.as_ptr(),
            REPLACEFILE_WRITE_THROUGH,
            null::<core::ffi::c_void>().cast_mut(),
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::super::lista::testes::{categoria, exemplo, favorito};
    use super::*;

    fn guarda() -> (tempfile::TempDir, Guarda) {
        let pasta = tempfile::tempdir().unwrap();
        let mut g = Guarda::nova(pasta.path().join("RustNotes"));
        g.espera = Duration::from_millis(300);
        (pasta, g)
    }

    fn incluir(id: &str) -> [Mudanca; 1] {
        [Mudanca::Incluir(vec![favorito(id, None)])]
    }

    fn ids(l: &Lista) -> Vec<&str> {
        l.favoritos.iter().map(|f| &*f.id).collect()
    }

    fn arquivos(g: &Guarda, parte: &str) -> Vec<PathBuf> {
        let todos = std::fs::read_dir(&g.pasta)
            .unwrap()
            .map(|e| e.unwrap().path());
        todos
            .filter(|p| p.to_string_lossy().contains(parte))
            .collect()
    }

    #[test]
    fn guarda_e_devolve_a_mesma_lista() {
        let (_p, g) = guarda();
        assert_eq!(g.ler().unwrap(), Lida::default());
        assert!(!g.pasta.exists(), "ler não cria nada");
        let e = exemplo();
        let mut m: Vec<_> = e.categorias.iter().cloned().map(Mudanca::Criar).collect();
        m.push(Mudanca::Incluir(e.favoritos.clone()));
        assert_eq!(g.mudar(&m).unwrap().lista, e);
        let lida = g.ler().unwrap();
        assert_eq!((lida.lista, lida.aviso, lida.so_leitura), (e, None, false));
        assert!(arquivos(&g, ".novo").is_empty());
    }

    #[test]
    fn duas_janelas_nao_apagam_o_que_a_outra_fez() {
        let (_p, mut g) = guarda();
        g.espera = Duration::from_secs(60);
        std::thread::scope(|s| {
            for janela in 0..4 {
                let g = g.clone();
                s.spawn(move || {
                    for i in 0..15 {
                        g.mudar(&incluir(&format!("{janela}-{i}"))).unwrap();
                        let lida = g.ler().unwrap();
                        assert_eq!(lida.aviso, None);
                    }
                });
            }
        });
        assert_eq!(g.ler().unwrap().lista.favoritos.len(), 60);
    }

    #[test]
    fn danificado_usa_a_copia_anterior_e_nada_se_perde() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        g.mudar(&incluir("dois")).unwrap();
        for estrago in [
            "",
            "{",
            "[]",
            "\0\0\0\0",
            r#"{"versao":1,"favoritos":[{}]}"#,
        ] {
            std::fs::write(g.atual(), estrago).unwrap();
            let lida = g.ler().unwrap();
            assert_eq!(ids(&lida.lista), ["um"], "{estrago:?}");
            assert!(lida.aviso.is_some());
        }
        // A próxima mudança conserta, sem jogar fora o danificado nem a cópia boa.
        let lida = g.mudar(&incluir("três")).unwrap();
        assert_eq!(ids(&lida.lista), ["um", "três"]);
        assert_eq!(g.ler().unwrap().aviso, None);
        assert_eq!(arquivos(&g, "danificado").len(), 1);
        assert!(matches!(conteudo(&g.anterior()).unwrap(), Conteudo::Bom(l) if ids(&l) == ["um"]));
    }

    #[test]
    fn a_troca_interrompida_deixa_a_lista_anterior() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        g.mudar(&incluir("dois")).unwrap();
        // Como o `ReplaceFile` deixa a pasta se a luz cair no pior momento.
        std::fs::rename(g.atual(), g.anterior()).unwrap();
        let lida = g.ler().unwrap();
        assert_eq!(ids(&lida.lista), ["um", "dois"]);
        assert!(lida.aviso.is_some());
        assert_eq!(ids(&g.mudar(&incluir("três")).unwrap().lista).len(), 3);
        assert_eq!(g.ler().unwrap().aviso, None);
    }

    #[test]
    fn os_dois_danificados_ficam_guardados() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        g.mudar(&incluir("dois")).unwrap();
        std::fs::write(g.atual(), "x").unwrap();
        std::fs::write(g.anterior(), "y").unwrap();
        assert!(g.ler().unwrap().aviso.is_some());
        g.mudar(&incluir("novo")).unwrap();
        g.mudar(&incluir("outro")).unwrap();
        assert_eq!(arquivos(&g, "danificado").len(), 2);
        assert_eq!(ids(&g.ler().unwrap().lista), ["novo", "outro"]);
    }

    #[test]
    fn arquivo_que_nao_abre_e_um_erro_e_nao_uma_lista_vazia() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        let preso = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(g.atual())
            .unwrap();
        assert!(g.ler().is_err());
        assert!(g.mudar(&incluir("dois")).is_err());
        drop(preso);
        assert_eq!(ids(&g.ler().unwrap().lista), ["um"]);
        assert!(arquivos(&g, ".novo").is_empty());
    }

    #[test]
    fn quem_esta_lendo_nao_impede_a_leitura_mas_a_troca_falha_inteira() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        // Sem permitir apagar, como alguns antivírus.
        let preso = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(g.atual())
            .unwrap();
        assert!(g.mudar(&incluir("dois")).is_err());
        assert_eq!(ids(&g.ler().unwrap().lista), ["um"]);
        assert!(arquivos(&g, ".novo").is_empty());
        drop(preso);
        assert_eq!(
            ids(&g.mudar(&incluir("dois")).unwrap().lista),
            ["um", "dois"]
        );
    }

    #[test]
    fn outra_janela_travada_e_um_erro_com_motivo() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        let trava = g.travar().unwrap();
        let e = g.mudar(&incluir("dois")).unwrap_err().to_string();
        assert!(e.contains("outra janela"), "{e}");
        drop(trava);
        g.mudar(&incluir("dois")).unwrap();
    }

    #[test]
    fn versao_mais_nova_so_pode_ser_lida() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        for texto in [
            r#"{"versao":2,"favoritos":[],"categorias":[],"novidade":1}"#,
            r#"{"versao":2,"favoritos":"mudou"}"#,
        ] {
            std::fs::write(g.atual(), texto).unwrap();
            let lida = g.ler().unwrap();
            assert!(lida.so_leitura && lida.aviso.is_some());
            assert!(g.mudar(&incluir("dois")).is_err());
            assert_eq!(std::fs::read_to_string(g.atual()).unwrap(), texto);
        }
    }

    #[test]
    fn aceita_o_que_foi_editado_a_mao() {
        let (_p, g) = guarda();
        g.mudar(&[Mudanca::Criar(categoria("a", None))]).unwrap();
        let texto = r#"{"versao":1,"favoritos":[
            {"id":"x","nome":"X","pasta":"C:\\logs","modelo":"catalina.out","categoria":"sumiu"}]}"#;
        std::fs::write(g.atual(), format!("\u{FEFF}{texto}")).unwrap();
        let lida = g.ler().unwrap();
        assert_eq!((lida.aviso, ids(&lida.lista)), (None, vec!["x"]));
        assert_eq!(lida.lista.favoritos[0].categoria, None);
    }

    #[test]
    fn mudanca_que_nao_muda_nada_nao_grava() {
        let (_p, g) = guarda();
        g.mudar(&incluir("um")).unwrap();
        let antes = g.marca().unwrap();
        g.mudar(&[Mudanca::Remover("sumiu".into())]).unwrap();
        assert_eq!(g.marca().unwrap(), antes);
        assert!(!g.anterior().exists());
    }
}
