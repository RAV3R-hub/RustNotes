//! O botão Extrair, as mensagens da gravação e a pergunta antes de fechar.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use eframe::egui::{self, Align2, Button, Color32, Key, Modifiers, Ui, ViewportCommand, vec2};
use rustnotes_core::fio;
use rustnotes_core::pacote::tamanho_legivel;

use super::edicao::Depois;
use super::{Aba, Janela, tema};
use crate::extrair::{Gravacao, nome_sugerido, so_o_nome};
use crate::leitura::{Comando, Pedido, Versao, Vista};

/// O que a aba pede à janela, que é quem abre diálogos e outras abas.
pub(super) enum ParaAJanela {
    /// Escolher onde gravar o que está nesta tela.
    Extrair(Versao),
    OutroNome,
    /// Escolher onde salvar o texto editado.
    SalvarComo,
    /// Há alterações, e isto as perderia.
    SalvarAntes(Depois),
    Abrir(PathBuf),
    MostrarNaPasta(PathBuf),
}

/// Para que serve o arquivo escolhido no diálogo do Windows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Uso {
    Extrair(Versao),
    /// Do que já foi extraído, e só não conseguiu o nome.
    OutroNome,
    SalvarComo,
}

/// O que o diálogo do Windows mostra ao abrir.
pub(super) struct Sugestao {
    /// `None` leva a Documentos.
    pub pasta: Option<PathBuf>,
    pub nome: String,
    /// O texto editado, e não as linhas filtradas.
    pub salvar_como: bool,
}

type Salvar = dyn Fn(&Sugestao) -> Option<PathBuf> + Send + Sync;

/// O que é feito pelo Windows. Os testes põem outra coisa no lugar.
pub(super) struct Sistema {
    pub salvar: Arc<Salvar>,
    pub mostrar: Arc<dyn Fn(&Path) + Send + Sync>,
    /// Abre uma página no navegador.
    pub abrir_link: Arc<dyn Fn(&'static str) + Send + Sync>,
}

impl Sistema {
    pub fn do_windows() -> Self {
        Self {
            salvar: Arc::new(escolher_no_windows),
            mostrar: Arc::new(mostrar_na_pasta),
            abrir_link: Arc::new(abrir_link),
        }
    }
}

fn escolher_no_windows(s: &Sugestao) -> Option<PathBuf> {
    // Sem uma pasta, o diálogo abriria na última usada, que pode ser a do servidor.
    let documentos = || PathBuf::from("shell:Personal");
    let dialogo = rfd::FileDialog::new();
    let dialogo = if s.salvar_como {
        // Com um tipo escolhido, o Windows poderia acrescentar a extensão dele ao nome.
        dialogo
            .set_title("Salvar como")
            .add_filter("Todos os arquivos", &["*"])
    } else {
        dialogo
            .set_title("Extrair as linhas filtradas")
            .add_filter("Logs", &["log"])
            .add_filter("Todos os arquivos", &["*"])
    };
    dialogo
        .set_directory(s.pasta.clone().unwrap_or_else(documentos))
        .set_file_name(&s.nome)
        .save_file()
}

fn mostrar_na_pasta(caminho: &Path) {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut explorer = Command::new(Path::new(&windows).join("explorer.exe"));
    // As aspas ficam só no caminho, que não pode ter outras.
    explorer.raw_arg(format!("/select,\"{}\"", caminho.display()));
    let _ = explorer.spawn();
}

fn abrir_link(link: &'static str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // Em outra thread, porque o navegador pode demorar a abrir.
    fio::iniciar(move || {
        let largo = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (abrir, link) = (largo("open"), largo(link));
        let nada = std::ptr::null();
        // SAFETY: os dois textos terminam em zero e existem durante a chamada.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                abrir.as_ptr(),
                link.as_ptr(),
                nada,
                nada,
                SW_SHOWNORMAL,
            )
        };
    });
}

/// O que alguém quis fechar durante uma gravação.
#[derive(Clone, Copy)]
pub(super) enum Fechando {
    /// Pelo identificador, porque a posição pode mudar.
    Aba(u64),
    Programa,
}

/// A resposta do diálogo do Windows.
pub(super) struct Escolhido {
    aba: u64,
    uso: Uso,
    caminho: PathBuf,
}

impl Aba {
    pub(super) fn gravacao(&self) -> Option<Arc<Gravacao>> {
        self.leitura.tela().gravacao
    }

    pub(super) fn gravando(&self) -> bool {
        self.gravacao().is_some_and(|g| g.em_andamento())
    }

    pub(super) fn pode_extrair(&self, v: &Vista) -> bool {
        v.filtro.is_some() && !self.gravando()
    }

    /// Grava o que está na tela, com o que já foi escrito nos campos.
    pub(super) fn extrair(&mut self) {
        if let Some(v) = self.leitura.tela().vista
            && self.pode_extrair(&v)
        {
            self.aplicar_pendentes(v.rede);
            self.para_a_janela.push(ParaAJanela::Extrair(v.versao));
        }
    }

    pub(super) fn botao_extrair(&mut self, ui: &mut Ui, v: &Vista) {
        let livre = !self.gravando();
        let botao = ui.add_enabled(v.filtro.is_some() && livre, Button::new("Extrair…"));
        let botao = botao
            .on_hover_text("Grava as linhas filtradas em um arquivo novo")
            .on_disabled_hover_text(if livre {
                "Filtre as linhas primeiro"
            } else {
                "Espere a gravação em andamento terminar"
            });
        if botao.clicked() {
            self.aplicar_pendentes(v.rede);
            self.para_a_janela.push(ParaAJanela::Extrair(v.versao));
        }
    }

    /// Na barra de baixo.
    pub(super) fn andamento_da_gravacao(&self, ui: &mut Ui) {
        if let Some(Gravacao::Andando { feito, .. }) = self.gravacao().as_deref() {
            ui.separator();
            self.gravando_ate(ui, *feito);
        }
    }

    fn gravando_ate(&self, ui: &mut Ui, feito: u32) {
        ui.label(format!("Gravando resultado: {feito}%"));
        if ui.small_button("Cancelar").clicked() {
            self.leitura.pedir(Pedido::CancelarGravacao);
        }
    }

    pub(super) fn mensagem_da_gravacao(&mut self, ui: &mut Ui, g: &Gravacao) {
        let ruim = matches!(
            g,
            Gravacao::Erro(_) | Gravacao::SemNome { .. } | Gravacao::Pronta { dano: Some(_), .. }
        );
        let cor = if ruim {
            tema::FAIXA_DE_ERRO
        } else {
            tema::FAIXA_DE_AVISO
        };
        let conteudo = |ui: &mut Ui| {
            let dizer = |ui: &mut Ui, texto: &str| {
                ui.colored_label(Color32::WHITE, texto);
            };
            match g {
                Gravacao::Confirmar {
                    caminho,
                    ler,
                    substitui,
                } => {
                    let nome = so_o_nome(caminho);
                    if *substitui {
                        dizer(ui, &format!("{nome} já existe e será substituído."));
                    }
                    if *ler > 0 {
                        let ler = tamanho_legivel(*ler);
                        let texto = format!(
                            "Para gravar {nome}, é preciso ler {ler} pela rede, e isso pode demorar."
                        );
                        dizer(ui, &texto);
                    }
                    let botao = if *substitui { "Substituir" } else { "Gravar" };
                    if ui.button(botao).clicked() {
                        self.leitura.pedir(Pedido::ConfirmarGravacao);
                    }
                    if ui.button("Cancelar").clicked() {
                        self.leitura.pedir(Pedido::CancelarGravacao);
                    }
                }
                Gravacao::Andando { feito, .. } => {
                    ui.visuals_mut().override_text_color = Some(Color32::WHITE);
                    self.gravando_ate(ui, *feito);
                }
                Gravacao::SemNome { motivo, .. } => {
                    dizer(ui, motivo);
                    dizer(ui, "As linhas já foram gravadas, e só falta o nome.");
                    if ui.button("Escolher outro nome…").clicked() {
                        self.para_a_janela.push(ParaAJanela::OutroNome);
                    }
                    if ui.button("Cancelar gravação").clicked() {
                        self.leitura.pedir(Pedido::CancelarGravacao);
                    }
                }
                Gravacao::Pronta {
                    caminho,
                    texto,
                    dano,
                } => {
                    dizer(ui, texto);
                    if let Some(d) = dano {
                        dizer(ui, &format!("Atenção: {d}. Falta uma parte do resultado."));
                    }
                    let abrir = ui.button("Abrir em nova aba").clicked();
                    if abrir {
                        let caminho = caminho.clone();
                        self.para_a_janela.push(ParaAJanela::Abrir(caminho));
                    }
                    if ui.button("Mostrar na pasta").clicked() {
                        let caminho = caminho.clone();
                        self.para_a_janela
                            .push(ParaAJanela::MostrarNaPasta(caminho));
                    }
                    if ui.button("Fechar").clicked() || abrir {
                        self.leitura.pedir(Pedido::DispensarGravacao);
                    }
                }
                Gravacao::Aviso(texto) | Gravacao::Erro(texto) => {
                    dizer(ui, texto);
                    if ui.button("Fechar").clicked() {
                        self.leitura.pedir(Pedido::DispensarGravacao);
                    }
                }
            }
        };
        egui::Frame::new()
            .fill(cor)
            .inner_margin(6)
            .show(ui, |ui| ui.horizontal_wrapped(conteudo));
    }

    /// A pasta e o nome para o resultado do que está na tela.
    fn sugestao(&self, uso: Uso) -> Option<Sugestao> {
        let tela = self.leitura.tela();
        let salvar_como = uso == Uso::SalvarComo;
        if !salvar_como && let Some(Gravacao::SemNome { caminho, .. }) = tela.gravacao.as_deref() {
            return Some(Sugestao {
                pasta: caminho.parent().map(Path::to_owned),
                nome: so_o_nome(caminho),
                salvar_como,
            });
        }
        let v = tela.vista?;
        let entrada = v.pacote.as_ref().and_then(|p| p.entrada.clone());
        let origem = entrada.unwrap_or_else(|| so_o_nome(&v.caminho));
        let pasta = v.caminho.parent().filter(|_| !v.origem_na_rede);
        Some(Sugestao {
            // O diálogo não entende um caminho relativo.
            pasta: pasta.and_then(|p| std::path::absolute(p).ok()),
            nome: if salvar_como {
                origem
            } else {
                nome_sugerido(&origem)
            },
            salvar_como,
        })
    }
}

impl Janela {
    /// Depois de desenhar a aba ativa.
    pub(super) fn atender_a_aba(&mut self, ctx: &egui::Context) {
        let pedidos = std::mem::take(&mut self.abas[self.ativa].para_a_janela);
        for p in pedidos {
            match p {
                ParaAJanela::Extrair(v) => self.escolher_destino(ctx, Uso::Extrair(v)),
                ParaAJanela::OutroNome => self.escolher_destino(ctx, Uso::OutroNome),
                ParaAJanela::SalvarComo => self.escolher_destino(ctx, Uso::SalvarComo),
                ParaAJanela::SalvarAntes(depois) => {
                    self.salvar_antes(ctx, self.ativa, depois);
                }
                ParaAJanela::Abrir(caminho) => {
                    self.abrir(ctx, vec![caminho]);
                    ctx.request_repaint();
                }
                ParaAJanela::MostrarNaPasta(caminho) => (self.sistema.mostrar)(&caminho),
            }
        }
    }

    /// Em outra thread, para a janela continuar respondendo.
    fn escolher_destino(&self, ctx: &egui::Context, uso: Uso) {
        let aba = &self.abas[self.ativa];
        let Some(sugestao) = aba.sugestao(uso) else {
            return;
        };
        if self.escolhendo_arquivo.swap(true, Ordering::Relaxed) {
            return;
        }
        let (saida, ocupado) = (self.destinos.clone(), self.escolhendo_arquivo.clone());
        let (salvar, ctx, aba) = (self.sistema.salvar.clone(), ctx.clone(), aba.id);
        fio::iniciar(move || {
            if let Some(caminho) = salvar(&sugestao) {
                let mut saida = saida.lock().unwrap_or_else(PoisonError::into_inner);
                saida.push(Escolhido { aba, uso, caminho });
            }
            ocupado.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    /// A resposta vai para a aba que pediu, mesmo que outra esteja na tela.
    pub(super) fn receber_destinos(&mut self) {
        let mut destinos = self.destinos.lock().unwrap_or_else(PoisonError::into_inner);
        for d in destinos.drain(..) {
            let Some(aba) = self.abas.iter_mut().find(|a| a.id == d.aba) else {
                continue;
            };
            match d.uso {
                Uso::Extrair(versao) => aba.leitura.pedir(Pedido::Gravar(d.caminho, versao)),
                Uso::OutroNome => aba.leitura.pedir(Pedido::GravarComo(d.caminho)),
                Uso::SalvarComo => aba.mandar(Comando::SalvarComo(d.caminho)),
            }
        }
    }

    pub(super) fn pedir_para_fechar(&mut self, ctx: &egui::Context, i: usize) {
        if self.abas[i].falta_salvar() {
            self.salvar_antes(ctx, i, Depois::FecharAba);
        } else {
            self.fechar_sem_salvar(ctx, i);
        }
    }

    pub(super) fn fechar_sem_salvar(&mut self, ctx: &egui::Context, i: usize) {
        if self.abas[i].gravando() {
            self.fechando = Some(Fechando::Aba(self.abas[i].id));
        } else {
            self.fechar(ctx, i);
        }
    }

    /// Também roda com a janela minimizada.
    pub fn conferir_saida(&mut self, ctx: &egui::Context) {
        let (saindo, minimizada) = ctx.input(|i| {
            let v = i.viewport();
            (v.close_requested(), v.minimized == Some(true))
        });
        if !saindo || self.pode_sair || !self.perderia_algo() {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        if minimizada {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        }
        self.continuar_saindo(ctx);
    }

    pub(super) fn dialogo_de_fechar(&mut self, ctx: &egui::Context) {
        let Some(fechando) = self.fechando else {
            return;
        };
        let desta = |a: &&Aba| match fechando {
            Fechando::Aba(id) => a.id == id,
            Fechando::Programa => true,
        };
        let gravando = self.abas.iter().filter(desta).filter(|a| a.gravando());
        let nomes: Vec<String> = gravando
            .filter_map(|a| match a.gravacao().as_deref() {
                Some(Gravacao::Andando { caminho, .. } | Gravacao::SemNome { caminho, .. }) => {
                    Some(so_o_nome(caminho))
                }
                _ => None,
            })
            .collect();
        // Terminou enquanto a pergunta estava na tela: o resultado aparece no lugar dela.
        if nomes.is_empty() {
            self.fechando = None;
            return;
        }
        let mut continuar = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut fechar = false;
        egui::Window::new("Cancelar a gravação?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 80.0))
            .show(ctx, |ui| {
                ui.label(format!("Ainda falta terminar {}.", nomes.join(", ")));
                ui.label("Se fechar agora, o resultado não será gravado.");
                ui.horizontal(|ui| {
                    continuar |= ui.button("Continuar gravando").clicked();
                    fechar = ui.button("Cancelar gravação e fechar").clicked();
                });
            });
        if continuar {
            self.fechando = None;
            self.desistir_de_sair();
        } else if fechar {
            self.fechando = None;
            match fechando {
                Fechando::Aba(id) => {
                    if let Some(i) = self.abas.iter().position(|a| a.id == id) {
                        self.fechar(ctx, i);
                    }
                }
                Fechando::Programa => {
                    for a in &self.abas {
                        a.leitura.pedir(Pedido::CancelarGravacao);
                    }
                    self.pode_sair = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }
}
