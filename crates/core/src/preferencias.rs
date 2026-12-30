//! O jeito da janela que alguém escolheu. Perder isto só volta ao padrão.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::pacote::temporario::nome_sorteado;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tema {
    Claro,
    Escuro,
    #[default]
    Windows,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferencias {
    pub tema: Tema,
    pub favoritos_abertos: bool,
    pub largura_dos_favoritos: Option<f32>,
}

/// A pasta de cada usuário do Windows. `None` se o Windows não disser qual é.
pub fn pasta_do_usuario() -> Option<PathBuf> {
    let pasta = PathBuf::from(std::env::var_os("APPDATA")?);
    pasta.is_absolute().then(|| pasta.join("RustNotes"))
}

impl Preferencias {
    pub fn ler(pasta: &Path) -> Self {
        let texto = std::fs::read(pasta.join("janela.json")).unwrap_or_default();
        serde_json::from_slice(&texto).unwrap_or_default()
    }

    pub fn gravar(&self, pasta: &Path) -> io::Result<()> {
        std::fs::create_dir_all(pasta)?;
        let novo = pasta.join(format!("janela-{}.novo", nome_sorteado()));
        let r = std::fs::write(&novo, serde_json::to_vec_pretty(self)?)
            .and_then(|()| std::fs::rename(&novo, pasta.join("janela.json")));
        if r.is_err() {
            let _ = std::fs::remove_file(&novo);
        }
        r
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn lembra_e_volta_ao_padrao_se_o_arquivo_estragar() {
        let pasta = tempfile::tempdir().unwrap();
        let pasta = pasta.path().join("RustNotes");
        assert_eq!(Preferencias::ler(&pasta), Preferencias::default());
        let p = Preferencias {
            tema: Tema::Escuro,
            favoritos_abertos: true,
            largura_dos_favoritos: Some(250.0),
        };
        p.gravar(&pasta).unwrap();
        p.gravar(&pasta).unwrap();
        assert_eq!(Preferencias::ler(&pasta), p);
        assert_eq!(std::fs::read_dir(&pasta).unwrap().count(), 1);
        std::fs::write(pasta.join("janela.json"), r#"{"tema":"escuro","outro":1}"#).unwrap();
        assert_eq!(Preferencias::ler(&pasta).tema, Tema::Escuro);
        std::fs::write(pasta.join("janela.json"), "x").unwrap();
        assert_eq!(Preferencias::ler(&pasta), Preferencias::default());
    }
}
