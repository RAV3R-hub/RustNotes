//! Desenha as formas do `egui` na memória, sem placa de vídeo.
//!
//! As contas são as do `egui_glow`: cores já multiplicadas pela opacidade e misturadas
//! como estão, sem passar para a escala linear. É assim que o texto fica com o peso certo.

use std::collections::HashMap;

use eframe::egui::epaint::{ClippedPrimitive, ImageData, ImageDelta, Mesh, Primitive, Vertex};
use eframe::egui::{Color32, TextureFilter, TextureId};

/// Lado dos quadrados comparados entre um quadro e o anterior.
const LADO: usize = 64;

/// Em pontos da tela.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub largura: usize,
    pub altura: usize,
}

struct Textura {
    tamanho: [usize; 2],
    pontos: Vec<Color32>,
    suave: bool,
}

#[derive(Default)]
pub struct Pintor {
    texturas: HashMap<TextureId, Textura>,
    tamanho: [usize; 2],
    /// `0x00RRGGBB`, de cima para baixo, como o Windows recebe.
    quadro: Vec<u32>,
    /// Um resumo de cada quadrado do último quadro entregue.
    resumos: Vec<u64>,
    /// O tamanho a que os resumos se referem.
    resumido: [usize; 2],
    /// Para os testes compararem as letras com a conta completa.
    pub(super) sem_atalho: bool,
}

impl Pintor {
    pub fn receber(&mut self, id: TextureId, delta: &ImageDelta) {
        let ImageData::Color(imagem) = &delta.image;
        let [largura, altura] = imagem.resolution();
        let Some([x, y]) = delta.pos else {
            let nova = Textura {
                tamanho: imagem.resolution(),
                pontos: imagem.pixels().to_vec(),
                suave: delta.options.magnification == TextureFilter::Linear,
            };
            self.texturas.insert(id, nova);
            return;
        };
        let Some(t) = self.texturas.get_mut(&id) else {
            return;
        };
        if largura == 0 || x + largura > t.tamanho[0] || y + altura > t.tamanho[1] {
            return;
        }
        for (i, linha) in imagem.pixels().chunks_exact(largura).enumerate() {
            let inicio = (y + i) * t.tamanho[0] + x;
            t.pontos[inicio..inicio + largura].copy_from_slice(linha);
        }
    }

    pub fn liberar(&mut self, id: TextureId) {
        self.texturas.remove(&id);
    }

    pub fn pontos(&self) -> &[u32] {
        &self.quadro
    }

    pub fn pintar(
        &mut self,
        tamanho: [usize; 2],
        escala: f32,
        fundo: Color32,
        formas: &[ClippedPrimitive],
    ) {
        self.tamanho = tamanho;
        self.quadro.clear();
        self.quadro.resize(tamanho[0] * tamanho[1], juntar(fundo));
        for forma in formas {
            let Primitive::Mesh(malha) = &forma.primitive else {
                continue;
            };
            let Some(textura) = self.texturas.get(&malha.texture_id) else {
                continue;
            };
            let r = forma.clip_rect;
            let limite = |v: f32, max: usize| (v * escala).round().clamp(0.0, max as f32) as usize;
            let mut tela = Tela {
                quadro: &mut self.quadro,
                sem_atalho: self.sem_atalho,
                largura: tamanho[0],
                x: [limite(r.min.x, tamanho[0]), limite(r.max.x, tamanho[0])],
                y: [limite(r.min.y, tamanho[1]), limite(r.max.y, tamanho[1])],
            };
            if tela.x[0] < tela.x[1] && tela.y[0] < tela.y[1] {
                tela.malha(malha, escala, textura);
            }
        }
    }

    /// O último quadro não chegou à tela.
    pub fn esquecer(&mut self) {
        self.resumido = [0, 0];
    }

    /// As partes diferentes do que foi entregue da última vez, ou a tela toda.
    pub fn mudou(&mut self, tudo: bool) -> Vec<Area> {
        let [largura, altura] = self.tamanho;
        if largura == 0 || altura == 0 {
            return Vec::new();
        }
        let colunas = largura.div_ceil(LADO);
        let tudo = tudo || self.resumido != self.tamanho;
        self.resumido = self.tamanho;
        self.resumos.resize(colunas * altura.div_ceil(LADO), 0);
        let mut areas: Vec<Area> = Vec::new();
        let faixas = self.quadro.chunks(largura * LADO);
        for (i, (faixa, antigos)) in faixas.zip(self.resumos.chunks_mut(colunas)).enumerate() {
            let mut novos = vec![0u64; colunas];
            for linha in faixa.chunks_exact(largura) {
                for (resumo, trecho) in novos.iter_mut().zip(linha.chunks(LADO)) {
                    *resumo = resumir(*resumo, trecho);
                }
            }
            let y = i * LADO;
            let altura = faixa.len() / largura;
            let mut seguida = false;
            for (c, (antigo, novo)) in antigos.iter_mut().zip(&novos).enumerate() {
                let mudou = std::mem::replace(antigo, *novo) != *novo;
                let x = c * LADO;
                let ate = (x + LADO).min(largura);
                match areas.last_mut() {
                    _ if tudo || !mudou => {}
                    Some(a) if seguida => a.largura = ate - a.x,
                    _ => areas.push(Area {
                        x,
                        y,
                        largura: ate - x,
                        altura,
                    }),
                }
                seguida = mudou;
            }
        }
        if tudo {
            let (x, y) = (0, 0);
            return vec![Area {
                x,
                y,
                largura,
                altura,
            }];
        }
        areas
    }
}

/// Cada passo é reversível: uma diferença só não some no resumo.
fn resumir(resumo: u64, trecho: &[u32]) -> u64 {
    let passo = |r: u64, v: u64| (r.rotate_left(5) ^ v).wrapping_mul(0x517C_C1B7_2722_0A95);
    let (pares, resto) = trecho.as_chunks::<2>();
    let resto = resto.iter().map(|&v| u64::from(v));
    let pares = pares
        .iter()
        .map(|&[a, b]| u64::from(a) | u64::from(b) << 32);
    pares.chain(resto).fold(resumo, passo)
}

fn juntar(c: Color32) -> u32 {
    u32::from(c.r()) << 16 | u32::from(c.g()) << 8 | u32::from(c.b())
}

/// `a * b / 255`, arredondado, nos dois canais de cada vez.
fn vezes(dois: u32, por: u32) -> u32 {
    let v = dois * por + 0x0080_0080;
    ((v + ((v >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF
}

fn somar(a: u32, b: u32) -> u32 {
    let s = a + b;
    // O nono bit de cada canal diz que ele passou de 255.
    let passou = (s >> 8) & 0x0001_0001;
    (s | (passou * 0xFF)) & 0x00FF_00FF
}

fn misturar(embaixo: &mut u32, cor: Color32) {
    let resto = 255 - u32::from(cor.a());
    let c = juntar(cor);
    let vermelho_azul = somar(c & 0xFF_00FF, vezes(*embaixo & 0xFF_00FF, resto));
    let verde = somar((c >> 8) & 0xFF, vezes((*embaixo >> 8) & 0xFF, resto));
    *embaixo = vermelho_azul | verde << 8;
}

fn modular(a: Color32, b: Color32) -> Color32 {
    if a == Color32::WHITE {
        return b;
    }
    let v = |a: u8, b: u8| ((u32::from(a) * u32::from(b) + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(
        v(a.r(), b.r()),
        v(a.g(), b.g()),
        v(a.b(), b.b()),
        v(a.a(), b.a()),
    )
}

impl Textura {
    fn ponto(&self, x: i32, y: i32) -> Color32 {
        let x = x.clamp(0, self.tamanho[0] as i32 - 1) as usize;
        let y = y.clamp(0, self.tamanho[1] as i32 - 1) as usize;
        self.pontos[y * self.tamanho[0] + x]
    }

    /// Os `n` pontos seguidos a partir do meio de um deles, se `u` e `v` caírem no meio.
    fn trecho(&self, u: f32, v: f32, n: usize) -> Option<&[Color32]> {
        let inteiro = |t: f32, limite: usize| {
            let r = (t - 0.5).round();
            ((t - 0.5 - r).abs() < 0.02 && r >= 0.0 && r < limite as f32).then_some(r as usize)
        };
        let (x, y) = (inteiro(u, self.tamanho[0])?, inteiro(v, self.tamanho[1])?);
        let linha = &self.pontos[y * self.tamanho[0]..][..self.tamanho[0]];
        linha.get(x..x + n)
    }

    /// `u` e `v` em pontos da textura.
    fn cor(&self, u: f32, v: f32) -> Color32 {
        if !self.suave {
            return self.ponto(u.floor() as i32, v.floor() as i32);
        }
        let (u, v) = (u - 0.5, v - 0.5);
        let (x, y) = (u.floor(), v.floor());
        let (fx, fy) = (u - x, v - y);
        let (x, y) = (x as i32, y as i32);
        let perto = |f: f32| !(0.02..=0.98).contains(&f);
        if perto(fx) && perto(fy) {
            return self.ponto(x + fx.round() as i32, y + fy.round() as i32);
        }
        let quatro = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| self.ponto(x + i, y + j));
        let pesos = [
            (1.0 - fx) * (1.0 - fy),
            fx * (1.0 - fy),
            (1.0 - fx) * fy,
            fx * fy,
        ];
        let canal = |i: usize| {
            let soma: f32 = (0..4)
                .map(|k| f32::from(quatro[k].to_array()[i]) * pesos[k])
                .sum();
            (soma + 0.5) as u8
        };
        Color32::from_rgba_premultiplied(canal(0), canal(1), canal(2), canal(3))
    }
}

/// O quadro e o recorte atual.
struct Tela<'a> {
    quadro: &'a mut [u32],
    largura: usize,
    x: [usize; 2],
    y: [usize; 2],
    sem_atalho: bool,
}

/// Um valor que muda por igual ao longo da tela.
#[derive(Clone, Copy)]
struct Plano {
    origem: f32,
    dx: f32,
    dy: f32,
}

impl Plano {
    fn em(self, x: f32, y: f32) -> f32 {
        self.origem + self.dx * x + self.dy * y
    }
}

/// Onde a borda cruza a linha `y`. A ordem fixa dos pontos dá o mesmo resultado aos dois
/// triângulos que dividem a borda: nenhum ponto é pintado duas vezes nem esquecido.
fn cruzamento(a: [f32; 2], b: [f32; 2], y: f32) -> Option<f32> {
    let (a, b) = if (a[1], a[0]) <= (b[1], b[0]) {
        (a, b)
    } else {
        (b, a)
    };
    (a[1] <= y && y < b[1]).then(|| a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]))
}

impl Tela<'_> {
    fn malha(&mut self, malha: &Mesh, escala: f32, textura: &Textura) {
        for t in malha.indices.as_chunks::<3>().0 {
            let vertices = [t[0], t[1], t[2]].map(|i| malha.vertices.get(i as usize));
            if let [Some(a), Some(b), Some(c)] = vertices {
                self.triangulo([a, b, c], escala, textura);
            }
        }
    }

    fn triangulo(&mut self, vertices: [&Vertex; 3], escala: f32, textura: &Textura) {
        let p = vertices.map(|v| [v.pos.x * escala, v.pos.y * escala]);
        if p.iter().flatten().any(|v| !v.is_finite()) {
            return;
        }
        let (ab, ac) = (
            [p[1][0] - p[0][0], p[1][1] - p[0][1]],
            [p[2][0] - p[0][0], p[2][1] - p[0][1]],
        );
        let area = ab[0] * ac[1] - ab[1] * ac[0];
        if area == 0.0 || !area.is_finite() {
            return;
        }
        let (menor, maior) = p
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v[1]), b.max(v[1])));
        let ponto =
            |v: f32, [de, ate]: [usize; 2]| (v - 0.5).ceil().clamp(de as f32, ate as f32) as usize;
        let linhas = ponto(menor, self.y)..ponto(maior, self.y);
        if linhas.is_empty() {
            return;
        }
        let plano = |v: [f32; 3]| {
            let (b, c) = (v[1] - v[0], v[2] - v[0]);
            let dx = (b * ac[1] - c * ab[1]) / area;
            let dy = (c * ab[0] - b * ac[0]) / area;
            Plano {
                origem: v[0] - dx * p[0][0] - dy * p[0][1],
                dx,
                dy,
            }
        };
        let [largura, altura] = textura.tamanho.map(|t| t as f32);
        let uv = vertices.map(|v| [v.uv.x * largura, v.uv.y * altura]);
        let lisa = uv[0] == uv[1] && uv[1] == uv[2];
        let uma_cor = vertices.iter().all(|v| v.color == vertices[0].color);
        let u = plano(uv.map(|t| t[0]));
        let v = plano(uv.map(|t| t[1]));
        let canal = |i: usize| plano(vertices.map(|v| f32::from(v.color.to_array()[i])));
        let canais = [canal(0), canal(1), canal(2), canal(3)];
        let fixa = textura.cor(uv[0][0], uv[0][1]);
        let cor_fixa = modular(fixa, vertices[0].color);
        let igual = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // As letras: um ponto da textura para cada ponto da tela.
        let copia = uma_cor
            && !lisa
            && !self.sem_atalho
            && [(u.dx, 1.0), (u.dy, 0.0), (v.dx, 0.0), (v.dy, 1.0)]
                .iter()
                .all(|&(a, b)| igual(a, b));
        let x0 = |x: usize| x as f32 + 0.5;
        for y in linhas {
            let meio = y as f32 + 0.5;
            let bordas = [(0, 1), (1, 2), (2, 0)].map(|(i, j)| cruzamento(p[i], p[j], meio));
            let mut cruzou = bordas.into_iter().flatten();
            let (Some(a), Some(b)) = (cruzou.next(), cruzou.next()) else {
                continue;
            };
            let (de, ate) = (ponto(a.min(b), self.x), ponto(a.max(b), self.x));
            if de >= ate {
                continue;
            }
            let linha = &mut self.quadro[y * self.largura + de..y * self.largura + ate];
            if lisa && uma_cor {
                if cor_fixa.a() == 255 {
                    linha.fill(juntar(cor_fixa));
                } else if cor_fixa != Color32::TRANSPARENT {
                    linha.iter_mut().for_each(|e| misturar(e, cor_fixa));
                }
                continue;
            }
            if copia
                && let Some(pontos) =
                    textura.trecho(u.em(x0(de), meio), v.em(x0(de), meio), ate - de)
            {
                for (embaixo, &ponto) in linha.iter_mut().zip(pontos) {
                    if ponto != Color32::TRANSPARENT {
                        misturar(embaixo, modular(ponto, vertices[0].color));
                    }
                }
                continue;
            }
            for (i, embaixo) in linha.iter_mut().enumerate() {
                let x = (de + i) as f32 + 0.5;
                let cor = if uma_cor {
                    vertices[0].color
                } else {
                    let [r, g, b, a] = canais.map(|c| (c.em(x, meio) + 0.5) as u8);
                    Color32::from_rgba_premultiplied(r, g, b, a)
                };
                let da_textura = if lisa {
                    fixa
                } else {
                    textura.cor(u.em(x, meio), v.em(x, meio))
                };
                // Quase todo o espaço em volta de uma letra.
                if da_textura != Color32::TRANSPARENT {
                    misturar(embaixo, modular(da_textura, cor));
                }
            }
        }
    }
}
