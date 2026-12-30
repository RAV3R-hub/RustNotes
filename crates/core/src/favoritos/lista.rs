//! Os favoritos e as categorias, e as mudanças que alguém pode fazer neles.

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::modelo::{Formato, Modelo};
use crate::pacote::temporario::nome_sorteado;

/// Sobe quando o arquivo mudar de um jeito que as versões antigas não entendam.
pub const VERSAO: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lista {
    pub versao: u32,
    #[serde(default)]
    pub categorias: Vec<Categoria>,
    #[serde(default)]
    pub favoritos: Vec<Favorito>,
}

impl Default for Lista {
    fn default() -> Self {
        Self {
            versao: VERSAO,
            categorias: Vec::new(),
            favoritos: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Categoria {
    pub id: String,
    pub nome: String,
    #[serde(default)]
    pub recolhida: bool,
    /// A categoria de fora, em uma subcategoria.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dentro_de: Option<String>,
}

impl Categoria {
    pub fn nova(nome: &str, dentro_de: Option<String>) -> Self {
        Self {
            id: nome_sorteado(),
            nome: nome.trim().into(),
            recolhida: false,
            dentro_de,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Favorito {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categoria: Option<String>,
    pub nome: String,
    pub pasta: PathBuf,
    /// Como `app.{data}.log`.
    pub modelo: String,
    /// Como `AAAA-MM-DD`; ausente em um nome fixo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

impl Favorito {
    pub fn novo(nome: &str, categoria: Option<String>, pasta: PathBuf, modelo: &Modelo) -> Self {
        Self {
            id: nome_sorteado(),
            categoria,
            nome: nome.trim().into(),
            pasta,
            modelo: modelo.texto().into(),
            data: modelo.formato().map(|f| f.to_string()),
        }
    }

    /// O erro diz o que há de errado no arquivo de favoritos.
    pub fn modelo(&self) -> Result<Modelo, &'static str> {
        let formato = match &self.data {
            Some(f) => Some(Formato::ler(f).ok_or("O formato da data não é conhecido.")?),
            None => None,
        };
        Modelo::novo(&self.modelo, formato)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mudanca {
    Incluir(Vec<Favorito>),
    /// O favorito com o mesmo identificador passa a ser este, no mesmo lugar da lista.
    Editar(Favorito),
    Remover(String),
    Criar(Categoria),
    /// As que já existem, na ordem da barra, passam para dentro da nova, que fica no lugar da
    /// primeira.
    Agrupar {
        nova: Categoria,
        quais: Vec<String>,
    },
    Renomear(String, String),
    Recolher(String, bool),
    /// Com `tudo`, o que está dentro sai junto; sem, sobe um nível.
    Excluir {
        id: String,
        tudo: bool,
    },
    /// Para antes de outro favorito, ou para o fim da categoria.
    MoverFavorito {
        id: String,
        para: Option<String>,
        antes_de: Option<String>,
    },
    MoverCategoria {
        id: String,
        para: Option<String>,
        antes_de: Option<String>,
    },
}

impl Lista {
    pub fn categoria(&self, id: &str) -> Option<&Categoria> {
        self.categorias.iter().find(|c| c.id == id)
    }

    pub fn dentro_de<'a>(&'a self, id: Option<&'a str>) -> impl Iterator<Item = &'a Categoria> {
        let dela = move |c: &&Categoria| c.dentro_de.as_deref() == id;
        self.categorias.iter().filter(dela)
    }

    pub fn favoritos_em<'a>(&'a self, id: Option<&'a str>) -> impl Iterator<Item = &'a Favorito> {
        let dela = move |f: &&Favorito| f.categoria.as_deref() == id;
        self.favoritos.iter().filter(dela)
    }

    /// Ela mesma e todas as que estão dentro dela.
    pub fn ramo(&self, id: &str) -> HashSet<String> {
        let mut ramo = HashSet::from([id.to_owned()]);
        loop {
            let antes = ramo.len();
            let dentro = self.categorias.iter().filter(|c| {
                let fora = c.dentro_de.as_ref();
                fora.is_some_and(|f| ramo.contains(f))
            });
            let novas: Vec<_> = dentro.map(|c| c.id.clone()).collect();
            ramo.extend(novas);
            if ramo.len() == antes {
                return ramo;
            }
        }
    }

    /// O que alguém editou à mão pode ter referências quebradas: nada some da tela por isso.
    pub(super) fn arrumar(&mut self) {
        let mut vistos = HashSet::new();
        for id in self.categorias.iter_mut().map(|c| &mut c.id) {
            if id.is_empty() || !vistos.insert(id.clone()) {
                *id = nome_sorteado();
            }
        }
        let categorias = std::mem::take(&mut vistos);
        for f in &mut self.favoritos {
            if f.id.is_empty() || !vistos.insert(f.id.clone()) {
                f.id = nome_sorteado();
            }
            f.categoria.take_if(|c| !categorias.contains(c));
        }
        for i in 0..self.categorias.len() {
            // Uma dentro da outra, em círculo, nunca chegaria à raiz.
            let mut fora = self.categorias[i].dentro_de.clone();
            let mut passos = 0;
            while let Some(id) = fora {
                passos += 1;
                match self.categoria(&id) {
                    Some(c) if passos <= self.categorias.len() => fora = c.dentro_de.clone(),
                    _ => {
                        self.categorias[i].dentro_de = None;
                        break;
                    }
                }
            }
        }
    }

    /// Devolve se algo mudou. O que não existe mais, porque outra janela tirou, é ignorado.
    pub fn aplicar(&mut self, m: &Mudanca) -> bool {
        let antes = self.clone();
        match m.clone() {
            Mudanca::Incluir(novos) => {
                for mut f in novos {
                    f.categoria.take_if(|c| self.categoria(c).is_none());
                    self.favoritos.push(f);
                }
            }
            Mudanca::Editar(mut novo) => {
                novo.categoria.take_if(|c| self.categoria(c).is_none());
                if let Some(f) = self.favoritos.iter_mut().find(|f| f.id == novo.id) {
                    *f = novo;
                }
            }
            Mudanca::Remover(id) => self.favoritos.retain(|f| f.id != id),
            Mudanca::Criar(mut c) => {
                c.dentro_de.take_if(|f| self.categoria(f).is_none());
                self.categorias.push(c);
            }
            Mudanca::Agrupar { mut nova, quais } => {
                nova.dentro_de.take_if(|f| self.categoria(f).is_none());
                let fora = nova.dentro_de.as_ref();
                let vao: HashSet<_> = quais
                    .into_iter()
                    .filter(|q| fora.is_none_or(|f| !self.ramo(q).contains(f)))
                    .collect();
                if let Some(i) = self.categorias.iter().position(|c| vao.contains(&c.id)) {
                    for c in self.categorias.iter_mut().filter(|c| vao.contains(&c.id)) {
                        c.dentro_de = Some(nova.id.clone());
                    }
                    self.categorias.insert(i, nova);
                }
            }
            Mudanca::Renomear(id, nome) => {
                if let Some(c) = self.categorias.iter_mut().find(|c| c.id == id) {
                    c.nome = nome.trim().into();
                }
            }
            Mudanca::Recolher(id, sim) => {
                if let Some(c) = self.categorias.iter_mut().find(|c| c.id == id) {
                    c.recolhida = sim;
                }
            }
            Mudanca::Excluir { id, tudo } => self.excluir(&id, tudo),
            Mudanca::MoverFavorito { id, para, antes_de } => {
                let existe = para.as_ref().is_none_or(|p| self.categoria(p).is_some());
                if let Some(i) = self.favoritos.iter().position(|f| f.id == id)
                    && existe
                    && antes_de.as_ref() != Some(&id)
                {
                    let mut f = self.favoritos.remove(i);
                    f.categoria = para;
                    let onde = |a: String| self.favoritos.iter().position(|f| f.id == a);
                    let onde = antes_de.and_then(onde).unwrap_or(self.favoritos.len());
                    self.favoritos.insert(onde, f);
                }
            }
            Mudanca::MoverCategoria { id, para, antes_de } => {
                let ramo = self.ramo(&id);
                let serve = |p: &String| self.categoria(p).is_some() && !ramo.contains(p);
                if let Some(i) = self.categorias.iter().position(|c| c.id == id)
                    && para.as_ref().is_none_or(serve)
                    && antes_de.as_ref() != Some(&id)
                {
                    let mut c = self.categorias.remove(i);
                    c.dentro_de = para;
                    let onde = |a: String| self.categorias.iter().position(|c| c.id == a);
                    let onde = antes_de.and_then(onde).unwrap_or(self.categorias.len());
                    self.categorias.insert(onde, c);
                }
            }
        }
        *self != antes
    }

    fn excluir(&mut self, id: &str, tudo: bool) {
        let Some(c) = self.categoria(id) else {
            return;
        };
        let fora = c.dentro_de.clone();
        if tudo {
            let ramo = self.ramo(id);
            let dentro = |f: &Favorito| f.categoria.as_ref().is_some_and(|c| ramo.contains(c));
            self.favoritos.retain(|f| !dentro(f));
            self.categorias.retain(|c| !ramo.contains(&c.id));
            return;
        }
        self.categorias.retain(|c| c.id != id);
        let categorias = self.categorias.iter_mut().map(|c| &mut c.dentro_de);
        let favoritos = self.favoritos.iter_mut().map(|f| &mut f.categoria);
        for onde in categorias.chain(favoritos) {
            if onde.as_deref() == Some(id) {
                onde.clone_from(&fora);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod testes {
    use super::*;

    pub fn favorito(id: &str, categoria: Option<&str>) -> Favorito {
        Favorito {
            id: id.into(),
            categoria: categoria.map(String::from),
            nome: format!("Log {id}"),
            pasta: r"\\servidor-exemplo\logs".into(),
            modelo: "app.{data}.log".into(),
            data: Some("AAAA-MM-DD".into()),
        }
    }

    pub fn categoria(id: &str, dentro_de: Option<&str>) -> Categoria {
        Categoria {
            id: id.into(),
            nome: format!("Categoria {id}"),
            recolhida: false,
            dentro_de: dentro_de.map(String::from),
        }
    }

    /// `a` com `f1` e, dentro dela, `b` com `f2` e `f3`; `c` vazia; `f4` solto.
    pub fn exemplo() -> Lista {
        Lista {
            versao: VERSAO,
            categorias: vec![
                categoria("a", None),
                categoria("b", Some("a")),
                categoria("c", None),
            ],
            favoritos: vec![
                favorito("f1", Some("a")),
                favorito("f2", Some("b")),
                favorito("f3", Some("b")),
                favorito("f4", None),
            ],
        }
    }

    fn em(l: &Lista, c: Option<&str>) -> Vec<String> {
        l.favoritos_em(c).map(|f| f.id.clone()).collect()
    }

    fn mover(id: &str, para: Option<&str>, antes_de: Option<&str>) -> Mudanca {
        Mudanca::MoverFavorito {
            id: id.into(),
            para: para.map(String::from),
            antes_de: antes_de.map(String::from),
        }
    }

    #[test]
    fn excluir_uma_categoria_sobe_ou_leva_o_que_esta_dentro() {
        let excluir = |id: &str, tudo| Mudanca::Excluir {
            id: id.into(),
            tudo,
        };
        let mut l = exemplo();
        assert!(l.aplicar(&excluir("b", false)));
        assert_eq!(em(&l, Some("a")), ["f1", "f2", "f3"]);
        assert!(l.aplicar(&excluir("a", false)));
        assert_eq!(em(&l, None), ["f1", "f2", "f3", "f4"]);

        let mut l = exemplo();
        assert!(l.aplicar(&excluir("a", false)));
        assert_eq!(l.categoria("b").unwrap().dentro_de, None);
        assert_eq!(em(&l, Some("b")), ["f2", "f3"]);

        let mut l = exemplo();
        assert!(l.aplicar(&excluir("a", true)));
        assert_eq!((em(&l, None), l.categorias.len()), (vec!["f4".into()], 1));
        assert!(!l.aplicar(&excluir("a", true)));
    }

    #[test]
    fn mover_muda_a_ordem_e_a_categoria() {
        let mut l = exemplo();
        assert!(l.aplicar(&mover("f3", Some("b"), Some("f2"))));
        assert_eq!(em(&l, Some("b")), ["f3", "f2"]);
        assert!(l.aplicar(&mover("f4", Some("b"), None)));
        assert_eq!(em(&l, Some("b")), ["f3", "f2", "f4"]);
        assert!(l.aplicar(&mover("f1", None, None)));
        assert_eq!(em(&l, None), ["f1"]);
        // Outra janela pode ter excluído o destino ou o próprio favorito.
        assert!(!l.aplicar(&mover("f1", Some("sumiu"), None)));
        assert!(!l.aplicar(&mover("sumiu", None, None)));
        assert!(!l.aplicar(&mover("f1", None, Some("f1"))));
        assert_eq!(l.favoritos.len(), 4);
    }

    #[test]
    fn uma_categoria_nao_entra_nela_mesma() {
        let mover = |id: &str, para: Option<&str>| Mudanca::MoverCategoria {
            id: id.into(),
            para: para.map(String::from),
            antes_de: None,
        };
        let mut l = exemplo();
        assert!(!l.aplicar(&mover("a", Some("b"))));
        assert!(!l.aplicar(&mover("a", Some("a"))));
        assert!(l.aplicar(&mover("b", Some("c"))));
        assert_eq!(em(&l, Some("b")), ["f2", "f3"]);
        assert_eq!(l.ramo("c").len(), 2);
    }

    #[test]
    fn agrupar_cria_uma_e_poe_as_outras_dentro() {
        let agrupar = |dentro_de: Option<&str>, quais: &[&str]| Mudanca::Agrupar {
            nova: categoria("n", dentro_de),
            quais: quais.iter().map(|q| (*q).into()).collect(),
        };
        let mut l = exemplo();
        assert!(l.aplicar(&agrupar(None, &["c", "a", "sumiu"])));
        let ordem: Vec<_> = l.dentro_de(Some("n")).map(|c| &*c.id).collect();
        assert_eq!(ordem, ["a", "c"], "a ordem da barra");
        assert_eq!(l.ramo("n").len(), 4);
        assert_eq!(em(&l, Some("b")), ["f2", "f3"]);
        // Outra janela já excluiu todas: não sobra uma vazia.
        let antes = exemplo();
        let mut l = antes.clone();
        assert!(!l.aplicar(&agrupar(None, &["sumiu"])));
        assert_eq!(l, antes);
        // A nova não fica dentro de uma das que ela junta.
        assert!(!l.aplicar(&agrupar(Some("b"), &["a"])));
        assert_eq!(l, antes);
    }

    #[test]
    fn referencias_quebradas_voltam_para_a_raiz() {
        let mut l = exemplo();
        l.categorias = vec![
            categoria("a", Some("b")),
            categoria("b", Some("a")),
            categoria("c", Some("sumiu")),
            categoria("c", None),
        ];
        l.favoritos.push(favorito("f1", Some("sumiu")));
        l.arrumar();
        assert_eq!(l.favoritos.len(), 5);
        assert_eq!(em(&l, None).len(), 2);
        let ids: HashSet<_> = l.categorias.iter().map(|c| &c.id).collect();
        assert_eq!(ids.len(), 4);
        // Todas chegam à raiz.
        let raizes: Vec<_> = l.dentro_de(None).map(|c| c.id.clone()).collect();
        let alcance: usize = raizes.iter().map(|r| l.ramo(r).len()).sum();
        assert_eq!(alcance, 4);
    }

    #[test]
    fn incluir_em_categoria_que_sumiu_nao_perde_o_favorito() {
        let mut l = exemplo();
        l.aplicar(&Mudanca::Incluir(vec![favorito("n", Some("sumiu"))]));
        assert_eq!(em(&l, None), ["f4", "n"]);
        l.aplicar(&Mudanca::Editar(Favorito {
            nome: "Outro".into(),
            ..favorito("f2", Some("sumiu"))
        }));
        assert_eq!(em(&l, None), ["f2", "f4", "n"]);
    }
}
