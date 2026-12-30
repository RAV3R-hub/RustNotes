use std::io::Write;
use std::sync::mpsc::channel;

use super::*;
use crate::edicao::{Cursor, Edicao, Escrito, Modo};
use crate::solto::Tempos;
use std::os::windows::fs::OpenOptionsExt;

const TUDO: [Passo; 10] = [
    Passo::Conferido,
    Passo::Criado,
    Passo::NoMeio,
    Passo::Copiado,
    Passo::Travado,
    Passo::Acrescentado,
    Passo::Fechado,
    Passo::TrocaUnica,
    Passo::OriginalRenomeado,
    Passo::Trocado,
];

struct Cena {
    e: Edicao,
    original: Arc<Original>,
    solto: Option<Arc<Soltavel>>,
    caminho: PathBuf,
    pasta: tempfile::TempDir,
}

fn abrir(caminho: &Path) -> (Edicao, Arc<Original>) {
    let fonte = FileSource::open(caminho).unwrap();
    let identidade = Arc::new((caminho.to_owned(), fonte.identidade().unwrap()));
    let len = fonte.len().unwrap();
    let fonte = Arc::new(fonte);
    let escrito = Arc::new(Escrito::novo(caminho.with_file_name("escrito")));
    (
        Edicao::nova(Editado::novo(fonte.clone(), len, escrito)),
        Arc::new(Original::novo(identidade, fonte, len).unwrap()),
    )
}

fn cena(texto: &[u8]) -> Cena {
    let pasta = tempfile::tempdir().unwrap();
    let caminho = pasta.path().join("exemplo.log");
    std::fs::write(&caminho, texto).unwrap();
    let (e, original) = abrir(&caminho);
    Cena {
        e,
        original,
        solto: None,
        caminho,
        pasta,
    }
}

impl Cena {
    fn trocar(&mut self, de: u64, ate: u64, por: &str) {
        let r = self
            .e
            .trocar(de..ate, por.as_bytes(), 0, Modo::Unico, Cursor::em(de));
        r.unwrap();
    }

    fn com(&self, onde: Onde, em: Pontos) -> Salvamento {
        self.no_disco(onde, em, u64::MAX)
    }

    fn no_disco(&self, onde: Onde, em: Pontos, livre: u64) -> Salvamento {
        let s = Salvando::iniciar(
            Pedido {
                texto: (*self.e.texto).clone(),
                enc: TextEncoding::Utf8,
                original: self.original.clone(),
                solto: self.solto.clone(),
                livre: Arc::new(move |_: &Path| Ok(livre)),
                em,
            },
            onde,
        );
        esperar(&s)
    }

    fn salvar(&self) -> Salvamento {
        self.com(Onde::NoOriginal(Aceito::default()), sem_falhas())
    }

    fn arquivos(&self) -> Vec<String> {
        let nome = |e: io::Result<std::fs::DirEntry>| e.unwrap().file_name().into_string().unwrap();
        let mut nomes: Vec<_> = std::fs::read_dir(&self.pasta).unwrap().map(nome).collect();
        nomes.sort();
        nomes
    }

    fn no_arquivo(&self) -> Vec<u8> {
        std::fs::read(&self.caminho).unwrap()
    }

    fn acrescentar(&self, texto: &[u8]) {
        acrescentar(&self.caminho, texto);
    }
}

fn acrescentar(caminho: &Path, texto: &[u8]) {
    let mut f = OpenOptions::new().append(true).open(caminho).unwrap();
    f.write_all(texto).unwrap();
}

fn esperar(s: &Salvando) -> Salvamento {
    loop {
        if let Some(r) = s.resultado() {
            return r;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn sem_falhas() -> Pontos {
    Box::new(|_| Ok(()))
}

fn falha_em(passos: &[Passo]) -> Pontos {
    let passos = passos.to_vec();
    Box::new(move |p| {
        if passos.contains(&p) {
            return Err(io::Error::other("falha simulada"));
        }
        Ok(())
    })
}

fn em(passo: Passo, f: impl Fn() + Send + 'static) -> Pontos {
    Box::new(move |p| {
        if p == passo {
            f();
        }
        Ok(())
    })
}

fn pronto(s: Salvamento) -> Salvo {
    match s {
        Salvamento::Pronto(s) => s,
        outro => panic!("{outro:?}"),
    }
}

fn motivo(s: Salvamento) -> (String, bool) {
    match s {
        Salvamento::Erro { motivo, outro_nome } => (motivo, outro_nome),
        outro => panic!("{outro:?}"),
    }
}

#[test]
fn sem_mudancas_o_arquivo_sai_igual_byte_a_byte() {
    // Bytes inválidos, NUL, quebras misturadas, sem quebra no fim, e maior que um bloco.
    let mut texto = b"\xEF\xBB\xBFum\r\ndois\n\xFF\xC3\x28\0\r\r\n".to_vec();
    texto.extend((0..BLOCO * 2 + 77).map(|i| (i * 31 % 256) as u8));
    for texto in [&texto[..], b"", b"\xFF\xFEa\0\n"] {
        let c = cena(texto);
        assert_eq!(pronto(c.salvar()).bytes, texto.len() as u64);
        assert!(c.no_arquivo() == texto);
        let outro = c.pasta.path().join("outro.log");
        let destino = Onde::Outro(Destino::novo(&outro).unwrap());
        // O original aberto antes ainda pode ser lido.
        assert_eq!(pronto(c.com(destino, sem_falhas())).caminho, outro);
        assert!(std::fs::read(&outro).unwrap() == texto);
        assert_eq!(c.arquivos(), ["exemplo.log", "outro.log"]);
    }
}

#[test]
fn salva_o_que_mudou_e_so_isso() {
    let mut c = cena(b"um\r\n\xFFdois\ntres");
    c.trocar(0, 2, "primeira");
    let salvo = pronto(c.salvar());
    assert_eq!(c.no_arquivo(), b"primeira\r\n\xFFdois\ntres");
    assert_eq!(salvo.caminho, c.caminho);
    assert_eq!(salvo.identidade, Identidade::do_caminho(&c.caminho).ok());
    assert_eq!((salvo.acrescentados, &salvo.sobra), (0, &None));
    assert_eq!(c.arquivos(), ["exemplo.log"]);
}

#[test]
fn uma_falha_em_qualquer_ponto_deixa_o_original_inteiro() {
    for passo in TUDO {
        let mut c = cena(b"original\n");
        c.trocar(0, 0, "novo ");
        // Só se chega ao segundo jeito de trocar se o primeiro falhar.
        let r = c.com(
            Onde::NoOriginal(Aceito::default()),
            match passo {
                Passo::OriginalRenomeado => falha_em(&[Passo::TrocaUnica, passo]),
                _ => falha_em(&[passo]),
            },
        );
        let esperado: &[u8] = match passo {
            // Troca em dois passos, ou depois de já ter trocado.
            Passo::TrocaUnica | Passo::Trocado => {
                pronto(r);
                b"novo original\n"
            }
            _ => {
                assert_eq!(motivo(r).0, "falha simulada", "{passo:?}");
                b"original\n"
            }
        };
        assert_eq!(c.no_arquivo(), esperado, "{passo:?}");
        assert_eq!(c.arquivos(), ["exemplo.log"], "{passo:?}");
        // E dá para tentar de novo.
        if esperado == b"original\n" {
            pronto(c.salvar());
            assert_eq!(c.no_arquivo(), b"novo original\n");
        }
    }
}

const ENCERRAR_EM: &str = "RUSTNOTES_TESTE_ENCERRAR_EM";
const ENCERRAR_ARQUIVO: &str = "RUSTNOTES_TESTE_ARQUIVO";

/// Roda em outro processo, a pedido do teste abaixo.
#[test]
#[ignore = "encerra o processo de propósito"]
fn filho_que_encerra_no_meio() {
    let Ok(passo) = std::env::var(ENCERRAR_EM) else {
        return;
    };
    let caminho = PathBuf::from(std::env::var_os(ENCERRAR_ARQUIVO).unwrap());
    let (mut e, original) = abrir(&caminho);
    e.trocar(0..0, b"novo ", 0, Modo::Unico, Cursor::em(0))
        .unwrap();
    let pedido = Pedido {
        texto: (*e.texto).clone(),
        enc: TextEncoding::Utf8,
        original,
        solto: None,
        livre: Arc::new(|_: &Path| Ok(u64::MAX)),
        em: Box::new(move |p| {
            if format!("{p:?}") == passo {
                std::process::exit(77);
            }
            let em_dois = passo == "OriginalRenomeado" && p == Passo::TrocaUnica;
            if em_dois {
                return Err(io::Error::other("sem troca única"));
            }
            Ok(())
        }),
    };
    let s = Salvando::iniciar(pedido, Onde::NoOriginal(Aceito::default()));
    esperar(&s);
}

#[test]
fn encerrar_a_forca_em_qualquer_ponto_nunca_perde_o_original() {
    for passo in TUDO {
        let pasta = tempfile::tempdir().unwrap();
        let caminho = pasta.path().join("exemplo.log");
        std::fs::write(&caminho, "original\n").unwrap();
        let filho = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact"])
            .arg("salvar::testes::filho_que_encerra_no_meio")
            .env(ENCERRAR_EM, format!("{passo:?}"))
            .env(ENCERRAR_ARQUIVO, &caminho)
            .output()
            .unwrap();
        assert_eq!(filho.status.code(), Some(77), "{passo:?}: {filho:?}");
        let ler = |p: &Path| std::fs::read(p).unwrap();
        if passo == Passo::OriginalRenomeado {
            // O único ponto em que o nome falta. O original está ao lado, inteiro.
            assert!(!caminho.exists());
            let nomes = std::fs::read_dir(&pasta)
                .unwrap()
                .map(|e| e.unwrap().path());
            let guardado: Vec<_> = nomes
                .filter(|p| p.to_string_lossy().contains(".rustnotes-original-"))
                .collect();
            assert_eq!(guardado.len(), 1);
            assert_eq!(ler(&guardado[0]), b"original\n");
        } else if passo == Passo::Trocado {
            assert_eq!(ler(&caminho), b"novo original\n");
        } else {
            assert_eq!(ler(&caminho), b"original\n", "{passo:?}");
        }
    }
}

#[test]
fn as_linhas_que_chegaram_ficam_no_fim() {
    let mut c = cena(b"um\ndois\n");
    c.trocar(0, 3, "");
    c.acrescentar(b"tres\n");
    assert_eq!(c.salvar(), Salvamento::Confirmar(Duvida::Cresceu(5)));
    assert_eq!(c.no_arquivo(), b"um\ndois\ntres\n");
    let aceito = Aceito {
        cresceu: true,
        alterado: None,
    };
    let caminho = c.caminho.clone();
    // Chega mais uma enquanto o texto é gravado.
    let r = c.com(
        Onde::NoOriginal(aceito),
        em(Passo::Copiado, move || acrescentar(&caminho, b"quatro\n")),
    );
    assert_eq!(pronto(r).acrescentados, 12);
    assert_eq!(c.no_arquivo(), b"dois\ntres\nquatro\n");
}

#[test]
fn a_linha_nova_nao_gruda_no_que_foi_escrito() {
    for (texto, escrito, novo, esperado) in [
        ("um\r\n", "fim", "novo\r\n", "um\r\nfim\r\nnovo\r\n"),
        ("um\n", "fim", "novo\n", "um\nfim\nnovo\n"),
        // O original parou no meio de uma linha, e o que chegou é o resto dela.
        ("um", "a", "zero\n", "umazero\n"),
    ] {
        let mut c = cena(texto.as_bytes());
        let fim = texto.len() as u64;
        c.trocar(fim, fim, escrito);
        let caminho = c.caminho.clone();
        let chega = em(Passo::Criado, move || {
            acrescentar(&caminho, novo.as_bytes())
        });
        pronto(c.com(Onde::NoOriginal(Aceito::default()), chega));
        assert_eq!(c.no_arquivo(), esperado.as_bytes());
    }
    let mut c = cena(b"um\n");
    c.trocar(0, 3, "");
    c.acrescentar(b"novo\n");
    let aceito = Aceito {
        cresceu: true,
        alterado: None,
    };
    pronto(c.com(Onde::NoOriginal(aceito), sem_falhas()));
    assert_eq!(c.no_arquivo(), b"novo\n", "sem uma linha vazia no começo");
}

#[test]
fn nao_salva_por_cima_do_que_mudou() {
    type Mudar = fn(&Path);
    let mudar: [(&str, Mudar); 4] = [
        ("truncado", |p| std::fs::write(p, "um").unwrap()),
        ("reescrito", |p| {
            std::fs::write(p, "outro texto maior\n").unwrap();
        }),
        ("tomou o lugar", |p| {
            std::fs::rename(p, p.with_extension("1")).unwrap();
            std::fs::write(p, "log do dia seguinte\n").unwrap();
        }),
        ("não está mais", |p| {
            std::fs::rename(p, p.with_extension("1")).unwrap();
        }),
    ];
    for (qual, mudar) in mudar {
        // Antes de salvar, no meio e logo antes da troca.
        for passo in [None, Some(Passo::NoMeio), Some(Passo::Copiado)] {
            let mut c = cena(b"um\ndois\n");
            c.trocar(3, 3, "x");
            let caminho = c.caminho.clone();
            let pontos = match passo {
                None => {
                    mudar(&caminho);
                    sem_falhas()
                }
                Some(p) => em(p, move || mudar(&caminho)),
            };
            let (m, _) = motivo(c.com(Onde::NoOriginal(Aceito::default()), pontos));
            assert!(m.contains(qual), "{qual} {passo:?}: {m}");
            let agora = std::fs::read(&c.caminho).ok();
            assert!(agora.is_none_or(|t| !t.windows(5).any(|w| w == b"xdois")));
            assert!(c.arquivos().iter().all(|n| !n.contains("rustnotes")));
        }
    }
}

#[test]
fn com_o_original_substituido_ainda_da_para_salvar_com_outro_nome() {
    let mut c = cena(b"um\n");
    c.trocar(0, 0, "x");
    std::fs::rename(&c.caminho, c.pasta.path().join("antigo.log")).unwrap();
    std::fs::write(&c.caminho, "novo\n").unwrap();
    let outro = c.pasta.path().join("outro.log");
    let destino = Destino::novo(&outro).unwrap();
    pronto(c.com(Onde::Outro(destino), sem_falhas()));
    assert_eq!(std::fs::read(&outro).unwrap(), b"xum\n");
    assert_eq!(c.no_arquivo(), b"novo\n");
    // Reescrito, nem isso: uma parte do texto não existe mais.
    let mut c = cena(b"um\n");
    c.trocar(0, 0, "x");
    std::fs::write(&c.caminho, "outra coisa\n").unwrap();
    let destino = Destino::novo(&c.pasta.path().join("outro.log")).unwrap();
    assert!(!motivo(c.com(Onde::Outro(destino), sem_falhas())).1);
    assert_eq!(c.arquivos(), ["exemplo.log"]);
}

#[test]
fn uma_alteracao_no_mesmo_tamanho_precisa_ser_confirmada() {
    let texto = b"0123456789".repeat(2000);
    let mut c = cena(&texto);
    c.trocar(0, 0, "x");
    // No meio do arquivo, onde as amostras não veem.
    let f = OpenOptions::new().write(true).open(&c.caminho).unwrap();
    std::os::windows::fs::FileExt::seek_write(&f, b"ZZ", 10_000).unwrap();
    let depois = SystemTime::now() + std::time::Duration::from_secs(5);
    f.set_modified(depois).unwrap();
    drop(f);
    let Salvamento::Confirmar(Duvida::Alterado(quando)) = c.salvar() else {
        panic!("deveria perguntar");
    };
    let aceito = Aceito {
        cresceu: false,
        alterado: Some(quando),
    };
    let caminho = c.caminho.clone();
    // Mudou de novo durante o salvamento: não vale mais o que foi confirmado.
    let mexer = em(Passo::Copiado, move || {
        let f = OpenOptions::new().write(true).open(&caminho).unwrap();
        f.set_modified(depois + std::time::Duration::from_secs(5))
            .unwrap();
    });
    let (m, _) = motivo(c.com(Onde::NoOriginal(aceito), mexer));
    assert!(m.contains("durante o salvamento"), "{m}");
    let Salvamento::Confirmar(Duvida::Alterado(quando)) = c.salvar() else {
        panic!("deveria perguntar de novo");
    };
    let aceito = Aceito {
        cresceu: false,
        alterado: Some(quando),
    };
    pronto(c.com(Onde::NoOriginal(aceito), sem_falhas()));
    assert_eq!(c.no_arquivo().len(), texto.len() + 1);
}

#[test]
fn com_outro_programa_gravando_nada_muda() {
    let mut c = cena(b"um\n");
    c.trocar(0, 0, "x");
    let outro = OpenOptions::new().append(true).open(&c.caminho).unwrap();
    let (m, outro_nome) = motivo(c.salvar());
    assert!(m.contains("Outro programa") && outro_nome, "{m}");
    drop(outro);
    // Ou ele abre o arquivo durante o salvamento.
    let (envia, recebe) = channel();
    let caminho = c.caminho.clone();
    let abre = em(Passo::Copiado, move || {
        let f = OpenOptions::new().append(true).open(&caminho).unwrap();
        envia.send(f).unwrap();
    });
    let (m, _) = motivo(c.com(Onde::NoOriginal(Aceito::default()), abre));
    assert!(m.contains("Outro programa"), "{m}");
    assert_eq!(c.no_arquivo(), b"um\n");
    assert_eq!(c.arquivos(), ["exemplo.log"]);
    drop(recebe.recv());
    pronto(c.salvar());
}

#[test]
fn com_outro_programa_so_lendo_e_travando_nada_muda() {
    let mut c = cena(b"um\n");
    c.trocar(0, 0, "x");
    let mut opcoes = OpenOptions::new();
    let leitor = opcoes.read(true).share_mode(1).open(&c.caminho).unwrap();
    assert!(motivo(c.salvar()).1);
    assert_eq!(c.no_arquivo(), b"um\n");
    drop(leitor);
    pronto(c.salvar());
}

#[test]
fn somente_leitura_e_outros_nomes_do_mesmo_arquivo_sao_recusados() {
    let mut c = cena(b"um\n");
    c.trocar(0, 0, "x");
    let link = c.pasta.path().join("outro nome.log");
    std::fs::hard_link(&c.caminho, &link).unwrap();
    assert!(motivo(c.salvar()).0.contains("mais de um nome"));
    std::fs::remove_file(&link).unwrap();
    let mudar = |sim| {
        let mut p = std::fs::metadata(&c.caminho).unwrap().permissions();
        p.set_readonly(sim);
        std::fs::set_permissions(&c.caminho, p).unwrap();
    };
    mudar(true);
    assert!(motivo(c.salvar()).0.contains("somente leitura"));
    mudar(false);
    assert_eq!(c.no_arquivo(), b"um\n");
    pronto(c.salvar());
}

#[test]
fn sem_espaco_nem_comeca() {
    let mut c = cena(b"um\n");
    c.trocar(0, 0, "x");
    let onde = || Onde::NoOriginal(Aceito::default());
    let r = c.no_disco(onde(), falha_em(&[Passo::Criado]), FOLGA_NO_DISCO + 3);
    assert!(motivo(r).0.contains("espaço"), "faltou um byte");
    pronto(c.no_disco(onde(), sem_falhas(), FOLGA_NO_DISCO + 4));
    // O disco enche no meio.
    c.trocar(0, 0, "y");
    let (e, original) = abrir(&c.caminho);
    (c.e, c.original) = (e, original);
    c.trocar(0, 0, "y");
    let cheio: Pontos = Box::new(|p| match p {
        Passo::NoMeio => Err(io::ErrorKind::StorageFull.into()),
        _ => Ok(()),
    });
    assert!(motivo(c.com(onde(), cheio)).0.contains("espaço"));
    assert_eq!(c.no_arquivo(), b"xum\n");
    assert_eq!(c.arquivos(), ["exemplo.log"]);
}

#[test]
fn cancelar_no_meio_nao_deixa_nada() {
    let mut c = cena(&b"linha\n".repeat(200_000));
    c.trocar(0, 0, "x");
    let (chegou, espera) = channel();
    let (segue, continua) = channel::<()>();
    let continua = Mutex::new(continua);
    let s = Salvando::iniciar(
        Pedido {
            texto: (*c.e.texto).clone(),
            enc: TextEncoding::Utf8,
            original: c.original.clone(),
            solto: None,
            livre: Arc::new(|_: &Path| Ok(u64::MAX)),
            em: Box::new(move |p| {
                if p == Passo::NoMeio {
                    chegou.send(()).unwrap();
                    let _ = travar(&continua).recv();
                }
                Ok(())
            }),
        },
        Onde::NoOriginal(Aceito::default()),
    );
    espera.recv().unwrap();
    assert!(s.progresso() > 0.4 && !s.terminando());
    s.cancelar();
    drop(segue);
    assert_eq!(esperar(&s), Salvamento::Cancelado);
    assert_eq!(c.no_arquivo().len(), 1_200_000);
    assert_eq!(c.arquivos(), ["exemplo.log"]);
}

#[test]
fn mantem_permissoes_atributos_e_data_de_criacao() {
    let mut c = cena(b"um\n");
    // Só o dono, sem herdar nada da pasta.
    let usuario = std::env::var("USERNAME").unwrap();
    let r = std::process::Command::new("icacls")
        .arg(&c.caminho)
        .args(["/inheritance:r", "/grant:r"])
        .arg(format!("{usuario}:F"))
        .output()
        .unwrap();
    assert!(r.status.success(), "{r:?}");
    let antiga = SystemTime::now() - std::time::Duration::from_secs(90 * 24 * 3600);
    let f = OpenOptions::new().write(true).open(&c.caminho).unwrap();
    f.set_times(FileTimes::new().set_created(antiga)).unwrap();
    drop(f);
    let largo = para_o_windows(&c.caminho);
    // SAFETY: o caminho termina em zero.
    unsafe { SetFileAttributesW(largo.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
    let antes = (
        permissoes(&c.caminho),
        std::fs::metadata(&c.caminho).unwrap(),
    );
    let (e, original) = abrir(&c.caminho);
    (c.e, c.original) = (e, original);
    c.trocar(0, 0, "x");
    pronto(c.salvar());
    let dados = std::fs::metadata(&c.caminho).unwrap();
    assert_eq!(permissoes(&c.caminho), antes.0);
    assert_eq!(dados.created().unwrap(), antes.1.created().unwrap());
    // O Windows liga o atributo "arquivo" em tudo o que é gravado.
    let sem_arquivo = |m: &Metadata| m.file_attributes() & !FILE_ATTRIBUTE_ARCHIVE;
    assert_eq!(sem_arquivo(&dados), sem_arquivo(&antes.1));
    assert!(dados.modified().unwrap() >= antes.1.modified().unwrap());
}

/// A trava precisa ser solta para trocar os arquivos, e outro programa pode gravar bem aí.
#[test]
fn o_que_chega_no_instante_da_troca_tambem_fica() {
    for unica in [true, false] {
        let mut c = cena(b"um\ndois\n");
        c.trocar(0, 0, "zero\n");
        c.acrescentar(b"tres\n");
        let caminho = c.caminho.clone();
        let r = c.com(
            Onde::NoOriginal(Aceito {
                cresceu: true,
                alterado: None,
            }),
            Box::new(move |p| {
                if p == Passo::TrocaUnica {
                    acrescentar(&caminho, b"quatro\n");
                    if !unica {
                        return Err(io::Error::other("falha simulada"));
                    }
                }
                Ok(())
            }),
        );
        let salvo = pronto(r);
        assert_eq!(c.no_arquivo(), b"zero\num\ndois\ntres\nquatro\n");
        assert_eq!((salvo.acrescentados, salvo.bytes), (12, 25));
        assert_eq!(c.arquivos(), ["exemplo.log"]);
    }
}

const MS: Duration = Duration::from_millis(1);

/// O arquivo está na rede, em um servidor que não avisa do que ele mesmo grava.
fn na_rede(texto: &[u8]) -> Cena {
    let mut c = cena(texto);
    let caminho = c.caminho.clone();
    let abrir = move || {
        let f = FileSource::open(&caminho)?;
        let identidade = f.identidade().ok();
        Ok((Arc::new(f) as Arc<dyn ByteSource>, identidade))
    };
    let tempos = Tempos {
        esfriar: 300 * MS,
        ..Tempos::default()
    };
    let solto = Soltavel::novo(Box::new(abrir), 16, tempos).unwrap();
    let [_, fonte] = solto.acessos();
    let len = c.original.len;
    let escrito = Arc::new(Escrito::novo(c.pasta.path().join("escrito")));
    c.e = Edicao::nova(Editado::novo(fonte.clone(), len, escrito));
    c.original = Arc::new(Original::novo(c.original.identidade.clone(), fonte, len).unwrap());
    c.solto = Some(solto);
    c
}

/// O que o servidor gravou só aparece aqui depois de o arquivo ficar fechado por um tempo.
fn escondido(c: &Cena, texto: &'static [u8]) -> std::thread::JoinHandle<bool> {
    let (solto, caminho) = (c.solto.clone().unwrap(), c.caminho.clone());
    std::thread::spawn(move || {
        let (inicio, mut fechado) = (std::time::Instant::now(), None);
        while inicio.elapsed() < Duration::from_secs(3) {
            if solto.aberto() {
                fechado = None;
            } else if fechado
                .get_or_insert_with(std::time::Instant::now)
                .elapsed()
                > 100 * MS
            {
                acrescentar(&caminho, texto);
                return true;
            }
            std::thread::sleep(2 * MS);
        }
        false
    })
}

#[test]
fn na_rede_nao_salva_por_cima_de_linhas_que_o_windows_escondia() {
    let mut c = na_rede(b"um\ndois\n");
    let _segura = c.solto.as_ref().unwrap().segurar().unwrap();
    c.trocar(0, 2, "primeira");
    let servidor = escondido(&c, b"tres\n");
    let r = c.salvar();
    assert!(servidor.join().unwrap(), "{r:?}");
    let (motivo, outro_nome) = motivo(r);
    assert!(
        motivo.contains("recebendo linhas") && outro_nome,
        "{motivo}"
    );
    assert_eq!(c.no_arquivo(), b"um\ndois\ntres\n");
    assert_eq!(c.arquivos(), ["exemplo.log"]);
    // Agora que a novidade aparece, dá para decidir, e nada se perde.
    assert_eq!(c.salvar(), Salvamento::Confirmar(Duvida::Cresceu(5)));
    let aceito = Aceito {
        cresceu: true,
        alterado: None,
    };
    let salvo = pronto(c.com(Onde::NoOriginal(aceito), sem_falhas()));
    assert_eq!((salvo.acrescentados, salvo.perdidos), (5, 0));
    assert_eq!(c.no_arquivo(), b"primeira\ndois\ntres\n");
}

#[test]
fn na_rede_salva_um_arquivo_parado_e_da_para_cancelar_a_espera() {
    let mut c = na_rede(b"um\n");
    let _segura = c.solto.as_ref().unwrap().segurar().unwrap();
    c.trocar(0, 2, "novo");
    let s = Salvando::iniciar(
        Pedido {
            texto: (*c.e.texto).clone(),
            enc: TextEncoding::Utf8,
            original: c.original.clone(),
            solto: c.solto.clone(),
            livre: Arc::new(|_: &Path| Ok(u64::MAX)),
            em: sem_falhas(),
        },
        Onde::NoOriginal(Aceito::default()),
    );
    while !s.conferindo() {
        std::thread::sleep(MS);
    }
    s.cancelar();
    assert_eq!(esperar(&s), Salvamento::Cancelado);
    assert_eq!(c.no_arquivo(), b"um\n");
    pronto(c.salvar());
    assert_eq!(c.no_arquivo(), b"novo\n");
    assert_eq!(c.arquivos(), ["exemplo.log"]);
}

#[test]
fn na_rede_sem_sossego_nao_salva_por_cima() {
    let mut c = na_rede(b"um\n");
    c.trocar(0, 2, "novo");
    let parar = Arc::new(AtomicBool::new(false));
    let (fonte, fim) = (c.original.fonte.clone(), parar.clone());
    let le = std::thread::spawn(move || {
        while !fim.load(Ordering::Relaxed) {
            fonte.read_at(0, &mut [0; 1]).unwrap();
            std::thread::sleep(5 * MS);
        }
    });
    let (motivo, outro_nome) = motivo(c.salvar());
    parar.store(true, Ordering::Relaxed);
    le.join().unwrap();
    assert!(motivo.contains("confirmar o tamanho") && outro_nome);
    assert_eq!(c.no_arquivo(), b"um\n");
}
