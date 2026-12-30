use eframe::egui::epaint::{ClippedPrimitive, ImageDelta, Mesh, Primitive, Vertex, WHITE_UV};
use eframe::egui::{
    Color32, ColorImage, Pos2, Rect, TextureId, TextureOptions, ViewportId, pos2, vec2,
};

use super::pintor::{Area, Pintor};

const PRETO: Color32 = Color32::BLACK;

/// Uma textura de 2 x 2: o primeiro ponto é branco.
fn pintor() -> Pintor {
    let cores = [Color32::WHITE, Color32::RED, Color32::GREEN, Color32::BLUE];
    let imagem = ColorImage::new([2, 2], cores.to_vec());
    let mut p = Pintor::default();
    p.receber(
        TextureId::default(),
        &ImageDelta::full(imagem, TextureOptions::NEAREST),
    );
    p
}

fn recorte(area: Rect, m: Mesh) -> ClippedPrimitive {
    ClippedPrimitive {
        clip_rect: area,
        primitive: Primitive::Mesh(m),
    }
}

fn tela(l: f32, a: f32) -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(l, a))
}

fn retangulo(r: Rect, cor: Color32) -> Mesh {
    let mut m = Mesh::default();
    m.add_colored_rect(r, cor);
    m
}

fn vertice(x: f32, y: f32, cor: Color32) -> Vertex {
    Vertex {
        pos: pos2(x, y),
        uv: WHITE_UV,
        color: cor,
    }
}

fn pintados(p: &Pintor) -> usize {
    p.pontos().iter().filter(|&&c| c != 0).count()
}

#[test]
fn retangulo_cobre_so_os_pontos_dele() {
    let mut p = pintor();
    let r = Rect::from_min_max(pos2(2.0, 1.0), pos2(5.0, 3.0));
    let m = retangulo(r, Color32::from_rgb(1, 2, 3));
    p.pintar([8, 4], 1.0, PRETO, &[recorte(tela(8.0, 4.0), m)]);
    for y in 0..4 {
        for x in 0..8 {
            let dentro = (2..5).contains(&x) && (1..3).contains(&y);
            let esperado = if dentro { 0x010203 } else { 0 };
            assert_eq!(p.pontos()[y * 8 + x], esperado, "{x},{y}");
        }
    }
}

#[test]
fn recorte_e_bordas_da_tela_sao_respeitados() {
    let mut p = pintor();
    let m = retangulo(
        Rect::from_min_max(pos2(-50.0, -50.0), pos2(50.0, 50.0)),
        Color32::WHITE,
    );
    let area = Rect::from_min_max(pos2(1.0, 1.0), pos2(3.0, 100.0));
    p.pintar([8, 4], 1.0, PRETO, &[recorte(area, m)]);
    assert_eq!(pintados(&p), 2 * 3);
    assert_eq!(p.pontos()[8 + 1], 0xFFFFFF);
}

#[test]
fn escala_da_tela_multiplica_as_medidas() {
    let mut p = pintor();
    let m = retangulo(
        Rect::from_min_max(pos2(1.0, 1.0), pos2(2.0, 2.0)),
        Color32::WHITE,
    );
    p.pintar([10, 10], 2.0, PRETO, &[recorte(tela(5.0, 5.0), m)]);
    assert_eq!(pintados(&p), 4);
}

/// Se a divisa fosse pintada duas vezes, uma cor transparente mostraria a emenda.
#[test]
fn triangulos_vizinhos_nao_se_sobrepoem_nem_deixam_falhas() {
    let cor = Color32::from_rgba_premultiplied(100, 100, 100, 128);
    let pontos = [(0.3, 0.7), (37.9, 2.1), (30.2, 39.6), (1.4, 33.3)];
    let centro = (17.77, 13.13);
    let mut m = Mesh::default();
    m.vertices.push(vertice(centro.0, centro.1, cor));
    m.vertices.extend(pontos.map(|(x, y)| vertice(x, y, cor)));
    for i in 0..4 {
        m.add_triangle(0, 1 + i, 1 + (i + 1) % 4);
    }
    let mut p = pintor();
    p.pintar([40, 40], 1.0, PRETO, &[recorte(tela(40.0, 40.0), m)]);
    let cores: std::collections::BTreeSet<u32> = p.pontos().iter().copied().collect();
    assert_eq!(cores.into_iter().collect::<Vec<_>>(), [0, 0x646464]);
    // Em cada linha, os pontos pintados são seguidos.
    for linha in p.pontos().chunks(40) {
        let trocas = linha
            .windows(2)
            .filter(|w| (w[0] == 0) != (w[1] == 0))
            .count();
        assert!(trocas <= 2, "falha no meio");
    }
}

#[test]
fn transparencia_soma_ao_que_esta_embaixo() {
    let meio = Color32::from_rgba_premultiplied(100, 0, 0, 128);
    let mut p = pintor();
    let m = retangulo(tela(1.0, 1.0), meio);
    p.pintar(
        [1, 1],
        1.0,
        Color32::from_rgb(200, 100, 255),
        &[recorte(tela(1.0, 1.0), m)],
    );
    // 100 + 200 * 127/255, 100 * 127/255 e 255 * 127/255.
    assert_eq!(p.pontos()[0], 200 << 16 | 50 << 8 | 127);
    // Sem opacidade, a cor só ilumina, e não passa de 255.
    let luz = retangulo(
        tela(1.0, 1.0),
        Color32::from_rgba_premultiplied(100, 100, 100, 0),
    );
    p.pintar(
        [1, 1],
        1.0,
        Color32::from_rgb(200, 100, 255),
        &[recorte(tela(1.0, 1.0), luz)],
    );
    assert_eq!(p.pontos()[0], 0xFF_C8_FF);
}

#[test]
fn cor_varia_entre_os_cantos() {
    let mut m = Mesh::default();
    let (preto, branco) = (Color32::BLACK, Color32::WHITE);
    m.vertices.extend([
        vertice(0.0, 0.0, preto),
        vertice(256.0, 0.0, branco),
        vertice(0.0, 4.0, preto),
        vertice(256.0, 4.0, branco),
    ]);
    m.add_triangle(0, 1, 2);
    m.add_triangle(2, 1, 3);
    let mut p = pintor();
    p.pintar([256, 4], 1.0, PRETO, &[recorte(tela(256.0, 4.0), m)]);
    for (i, c) in p.pontos().iter().enumerate() {
        let x = (i % 256) as i32;
        assert!(((c & 0xFF) as i32 - x).abs() <= 1, "{x}: {c:x}");
    }
}

#[test]
fn textura_e_copiada_ponto_a_ponto() {
    let mut p = pintor();
    let mut m = Mesh::default();
    let toda = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    m.add_rect_with_uv(
        Rect::from_min_size(pos2(3.0, 0.0), vec2(2.0, 2.0)),
        toda,
        Color32::WHITE,
    );
    p.pintar([5, 2], 1.0, PRETO, &[recorte(tela(5.0, 2.0), m)]);
    assert_eq!(p.pontos()[3..5], [0xFFFFFF, 0xFF0000]);
    assert_eq!(p.pontos()[8..10], [0x00FF00, 0x0000FF]);
}

#[test]
fn textura_pode_ser_trocada_em_parte_e_liberada() {
    let mut p = pintor();
    let ponto = ColorImage::new([1, 1], vec![Color32::from_rgb(9, 9, 9)]);
    let delta = ImageDelta::partial([1, 1], ponto, TextureOptions::NEAREST);
    p.receber(TextureId::default(), &delta);
    let mut m = Mesh::default();
    let toda = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    m.add_rect_with_uv(tela(2.0, 2.0), toda, Color32::WHITE);
    p.pintar([2, 2], 1.0, PRETO, &[recorte(tela(2.0, 2.0), m.clone())]);
    assert_eq!(p.pontos(), [0xFFFFFF, 0xFF0000, 0x00FF00, 0x090909]);
    p.liberar(TextureId::default());
    p.pintar([2, 2], 1.0, PRETO, &[recorte(tela(2.0, 2.0), m)]);
    assert_eq!(pintados(&p), 0);
}

#[test]
fn medidas_impossiveis_nao_quebram() {
    let mut p = pintor();
    let mut m = Mesh::default();
    let nan = f32::NAN;
    for (x, y) in [(nan, 0.0), (1e30, -1e30), (f32::INFINITY, 3.0), (0.0, 0.0)] {
        m.vertices.push(vertice(x, y, Color32::WHITE));
    }
    for t in [[0, 1, 2], [1, 2, 3], [3, 3, 3], [0, 0, 1]] {
        m.add_triangle(t[0], t[1], t[2]);
    }
    p.pintar([4, 4], 1.0, PRETO, &[recorte(tela(4.0, 4.0), m.clone())]);
    p.pintar([0, 0], 1.0, PRETO, &[recorte(tela(0.0, 0.0), m)]);
    assert!(p.mudou(true).is_empty());
}

#[test]
fn so_o_que_mudou_vai_para_a_tela() {
    let mut p = pintor();
    let tudo = [Area {
        x: 0,
        y: 0,
        largura: 300,
        altura: 200,
    }];
    let tamanho = [300, 200];
    p.pintar(tamanho, 1.0, PRETO, &[]);
    assert_eq!(p.mudou(false), tudo, "a primeira vez");
    p.pintar(tamanho, 1.0, PRETO, &[]);
    assert!(p.mudou(false).is_empty(), "nada mudou");
    assert_eq!(p.mudou(true), tudo, "o Windows pediu tudo");

    let ponto = |x: f32, y: f32| {
        let m = retangulo(
            Rect::from_min_size(pos2(x, y), vec2(1.0, 1.0)),
            Color32::WHITE,
        );
        recorte(tela(300.0, 200.0), m)
    };
    p.pintar(
        tamanho,
        1.0,
        PRETO,
        &[ponto(299.0, 199.0), ponto(70.0, 0.0)],
    );
    let mudou = p.mudou(false);
    let dentro = |x: usize, y: usize| {
        mudou
            .iter()
            .any(|a| (a.x..a.x + a.largura).contains(&x) && (a.y..a.y + a.altura).contains(&y))
    };
    assert!(dentro(299, 199) && dentro(70, 0) && !dentro(150, 100));
    assert!(
        mudou
            .iter()
            .all(|a| a.x + a.largura <= 300 && a.y + a.altura <= 200)
    );

    p.pintar([100, 100], 1.0, PRETO, &[]);
    assert_eq!(p.mudou(false).len(), 1, "o tamanho mudou");
}

/// As letras vêm de uma textura do próprio `egui`.
#[test]
fn texto_do_egui_aparece_e_o_atalho_nao_muda_nada() {
    for escala in [1.0, 1.25, 1.5, 2.0] {
        let ctx = eframe::egui::Context::default();
        let mut entrada = eframe::egui::RawInput {
            screen_rect: Some(tela(200.0, 60.0)),
            ..Default::default()
        };
        let raiz = entrada.viewports.entry(ViewportId::ROOT).or_default();
        raiz.native_pixels_per_point = Some(escala);
        let mut saida = ctx.run_ui(entrada, |ui| {
            ui.label("RustNotes: ação, 0123456789");
            ui.monospace("AS-6 {ERRO} [10:14]");
        });
        let deltas = std::mem::take(&mut saida.textures_delta.set);
        saida.textures_delta.clear();
        let formas = ctx.tessellate(std::mem::take(&mut saida.shapes), escala);
        let tamanho = [200.0, 60.0].map(|v| (v * escala) as usize);
        let pintar = |sem_atalho| {
            let mut p = Pintor::default();
            p.sem_atalho = sem_atalho;
            for (id, deltas) in &deltas {
                for d in deltas {
                    p.receber(*id, d);
                }
            }
            p.pintar(tamanho, escala, PRETO, &formas);
            p
        };
        let (com, sem) = (pintar(false), pintar(true));
        assert!(pintados(&com) > 300, "{escala}: {}", pintados(&com));
        assert!(com.pontos() == sem.pontos(), "{escala}");
    }
}
