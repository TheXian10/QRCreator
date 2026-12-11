//! Dibujo del QR decorado.
//!
//! El proceso tiene tres pasos:
//! 1. [`build_scene`] convierte el código QR y el estilo en una *escena*: capas de figuras
//!    geométricas ([`Prim`]) medidas en módulos (1 módulo = 1 unidad).
//! 2. [`rasterize`] pinta la escena en una imagen PNG del tamaño pedido, con bordes suaves
//!    (cada píxel se cubre según su distancia al borde de la figura), degradados, logo y texto.
//! 3. [`to_svg`] escribe la misma escena como SVG (vectorial, para imprenta).
//!
//! Así la vista previa, el PNG y el SVG salen siempre iguales. Además, [`verify`] intenta
//! leer la imagen como lo haría un móvil para avisar si el diseño es difícil de escanear.

use crate::qr::QrResult;
use crate::style::*;
use image::RgbaImage;

/// Una figura geométrica básica, en unidades de módulo.
#[derive(Clone, Debug)]
pub enum Prim {
    /// Rectángulo con radio por esquina: [arriba-izq, arriba-der, abajo-der, abajo-izq].
    RRect { x: f32, y: f32, w: f32, h: f32, r: [f32; 4] },
    Circle { cx: f32, cy: f32, r: f32 },
    Poly(Vec<(f32, f32)>),
    /// Forma con un agujero (el marco de los ojos, el borde).
    Ring(Box<Prim>, Box<Prim>),
}

impl Prim {
    fn bounds(&self) -> (f32, f32, f32, f32) {
        match self {
            Prim::RRect { x, y, w, h, .. } => (*x, *y, x + w, y + h),
            Prim::Circle { cx, cy, r } => (cx - r, cy - r, cx + r, cy + r),
            Prim::Poly(v) => {
                let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for &(x, y) in v {
                    b.0 = b.0.min(x);
                    b.1 = b.1.min(y);
                    b.2 = b.2.max(x);
                    b.3 = b.3.max(y);
                }
                b
            }
            Prim::Ring(o, _) => o.bounds(),
        }
    }

    /// Distancia con signo (negativa dentro), en unidades de módulo.
    fn sd(&self, px: f32, py: f32) -> f32 {
        match self {
            Prim::RRect { x, y, w, h, r } => {
                let hx = w * 0.5;
                let hy = h * 0.5;
                let qx0 = px - (x + hx);
                let qy0 = py - (y + hy);
                let rad = if qx0 > 0.0 {
                    if qy0 > 0.0 { r[2] } else { r[1] }
                } else if qy0 > 0.0 {
                    r[3]
                } else {
                    r[0]
                };
                let rad = rad.min(hx).min(hy).max(0.0);
                let qx = qx0.abs() - hx + rad;
                let qy = qy0.abs() - hy + rad;
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                qx.max(qy).min(0.0) + outside - rad
            }
            Prim::Circle { cx, cy, r } => ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r,
            Prim::Poly(v) => sd_poly(px, py, v),
            Prim::Ring(o, i) => o.sd(px, py).max(-i.sd(px, py)),
        }
    }
}

/// Distancia con signo a un polígono (negativa dentro). Algoritmo de Inigo Quilez.
fn sd_poly(px: f32, py: f32, v: &[(f32, f32)]) -> f32 {
    let n = v.len();
    let mut d = (px - v[0].0).powi(2) + (py - v[0].1).powi(2);
    let mut s = 1.0f32;
    let mut j = n - 1;
    for i in 0..n {
        let (ex, ey) = (v[j].0 - v[i].0, v[j].1 - v[i].1);
        let (wx, wy) = (px - v[i].0, py - v[i].1);
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let (bx, by) = (wx - ex * t, wy - ey * t);
        d = d.min(bx * bx + by * by);
        let c1 = py >= v[i].1;
        let c2 = py < v[j].1;
        let c3 = ex * wy > ey * wx;
        if (c1 && c2 && c3) || (!c1 && !c2 && !c3) {
            s = -s;
        }
        j = i;
    }
    s * d.sqrt()
}

/// Una capa: figuras pintadas con el mismo relleno.
#[derive(Clone)]
pub struct Layer {
    pub prims: Vec<Prim>,
    pub fill: Fill,
    /// Caja de referencia del degradado (x, y, ancho, alto).
    pub gbox: (f32, f32, f32, f32),
}

/// El texto del marco: contenido, centro, altura, ancho máximo y color.
#[derive(Clone)]
pub struct TextSpec {
    pub text: String,
    pub cx: f32,
    pub cy: f32,
    pub size: f32,
    pub max_w: f32,
    pub color: Rgba,
}

/// Todo lo que hay que dibujar, en unidades de módulo (`w` × `h`).
#[derive(Clone)]
pub struct Scene {
    pub w: f32,
    pub h: f32,
    pub layers: Vec<Layer>,
    /// Caja donde va el logo (x, y, lado).
    pub logo_box: Option<(f32, f32, f32)>,
    pub text: Option<TextSpec>,
    /// Recortar el logo en círculo.
    pub logo_round: bool,
    /// Esquina del primer módulo y número de módulos por lado.
    pub qr_origin: (f32, f32),
    pub qr_size: i32,
}

/// Refleja los radios de las esquinas en horizontal (`mx`) y/o vertical (`my`).
fn mirror(r: [f32; 4], mx: bool, my: bool) -> [f32; 4] {
    let mut r = r;
    if mx {
        r = [r[1], r[0], r[3], r[2]];
    }
    if my {
        r = [r[3], r[2], r[1], r[0]];
    }
    r
}

/// Estrella de cinco puntas (radio exterior `ro`, interior `ri`).
fn star(cx: f32, cy: f32, ro: f32, ri: f32) -> Prim {
    let mut v = Vec::with_capacity(10);
    for k in 0..10 {
        let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
        let r = if k % 2 == 0 { ro } else { ri };
        v.push((cx + r * a.cos(), cy + r * a.sin()));
    }
    Prim::Poly(v)
}

/// Corazón (curva paramétrica clásica) de tamaño `s`.
fn heart(cx: f32, cy: f32, s: f32) -> Prim {
    let k = 0.5 * s / 16.0 * 1.06;
    let mut v = Vec::with_capacity(32);
    for i in 0..32 {
        let t = i as f32 / 32.0 * std::f32::consts::TAU;
        let x = 16.0 * t.sin().powi(3);
        let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
        v.push((cx + x * k, cy - (y + 2.5) * k));
    }
    Prim::Poly(v)
}

/// Rombo con semidiagonal `e`.
fn diamond(cx: f32, cy: f32, e: f32) -> Prim {
    Prim::Poly(vec![(cx, cy - e), (cx + e, cy), (cx, cy + e), (cx - e, cy)])
}

/// Cruz "+" con brazos de largo `e` y medio grosor `a`.
fn plus(cx: f32, cy: f32, e: f32, a: f32) -> Prim {
    Prim::Poly(vec![
        (cx - a, cy - e),
        (cx + a, cy - e),
        (cx + a, cy - a),
        (cx + e, cy - a),
        (cx + e, cy + a),
        (cx + a, cy + a),
        (cx + a, cy + e),
        (cx - a, cy + e),
        (cx - a, cy + a),
        (cx - e, cy + a),
        (cx - e, cy - a),
        (cx - a, cy - a),
    ])
}

/// Octágono dentro de un cuadrado de lado `size`, con las esquinas cortadas `c`.
fn octagon(x: f32, y: f32, size: f32, c: f32) -> Prim {
    Prim::Poly(vec![
        (x + c, y),
        (x + size - c, y),
        (x + size, y + c),
        (x + size, y + size - c),
        (x + size - c, y + size),
        (x + c, y + size),
        (x, y + size - c),
        (x, y + c),
    ])
}

/// Hexágono regular de radio `r`.
fn hexagon(cx: f32, cy: f32, r: f32) -> Prim {
    let mut v = Vec::with_capacity(6);
    for k in 0..6 {
        let a = std::f32::consts::FRAC_PI_6 + k as f32 * std::f32::consts::FRAC_PI_3;
        v.push((cx + r * a.cos(), cy + r * a.sin()));
    }
    Prim::Poly(v)
}

/// Cruz en forma de "X" (la cruz "+" girada 45°).
fn cross(cx: f32, cy: f32, e: f32, a: f32) -> Prim {
    if let Prim::Poly(v) = plus(0.0, 0.0, e, a) {
        let (sn, cs) = std::f32::consts::FRAC_PI_4.sin_cos();
        Prim::Poly(v.into_iter().map(|(x, y)| (cx + x * cs - y * sn, cy + x * sn + y * cs)).collect())
    } else {
        unreachable!()
    }
}

/// «Cojín» (superelipse): un cuadrado de lados ligeramente curvos y esquinas suaves.
fn squircle(x: f32, y: f32, size: f32) -> Prim {
    let (cx, cy, r) = (x + size * 0.5, y + size * 0.5, size * 0.5);
    let mut v = Vec::with_capacity(72);
    for k in 0..72 {
        let a = k as f32 / 72.0 * std::f32::consts::TAU;
        let (c, s) = (a.cos(), a.sin());
        // Exponente 2/n con n = 5: lados casi rectos, esquinas redondas.
        v.push((cx + r * c.signum() * c.abs().powf(0.4), cy + r * s.signum() * s.abs().powf(0.4)));
    }
    Prim::Poly(v)
}

/// Escudo: lados rectos arriba y una punta redondeada abajo.
fn shield(x: f32, y: f32, size: f32) -> Prim {
    let s = size;
    let mut v = vec![(x, y), (x + s, y), (x + s, y + 0.5 * s)];
    // Curva del lado derecho hasta la punta y del izquierdo de vuelta.
    for k in 1..=10 {
        let t = k as f32 / 10.0;
        let (p0, p1, p2) = ((x + s, y + 0.5 * s), (x + s, y + 0.9 * s), (x + 0.5 * s, y + s));
        v.push(quad(p0, p1, p2, t));
    }
    for k in 1..10 {
        let t = k as f32 / 10.0;
        let (p0, p1, p2) = ((x + 0.5 * s, y + s), (x, y + 0.9 * s), (x, y + 0.5 * s));
        v.push(quad(p0, p1, p2, t));
    }
    v.push((x, y + 0.5 * s));
    Prim::Poly(v)
}

/// Punto de una curva cuadrática.
fn quad(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    (u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0, u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1)
}

/// Cuadrado con la esquina exterior cortada en diagonal (la esquina depende del ojo).
fn bevel(x: f32, y: f32, size: f32, cut: f32, mx: bool, my: bool) -> Prim {
    let (x1, y1) = (x + size, y + size);
    let pts = match (mx, my) {
        // Arriba a la izquierda.
        (false, false) => vec![(x + cut, y), (x1, y), (x1, y1), (x, y1), (x, y + cut)],
        // Arriba a la derecha.
        (true, false) => vec![(x, y), (x1 - cut, y), (x1, y + cut), (x1, y1), (x, y1)],
        // Abajo a la izquierda.
        (false, true) => vec![(x, y), (x1, y), (x1, y1), (x + cut, y1), (x, y1 - cut)],
        (true, true) => vec![(x, y), (x1, y), (x1, y1 - cut), (x1 - cut, y1), (x, y1)],
    };
    Prim::Poly(pts)
}

/// Rectángulo con el mismo radio en las cuatro esquinas.
fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> Prim {
    Prim::RRect { x, y, w, h, r: [r; 4] }
}

/// La figura de un módulo oscuro cuya casilla empieza en (fx, fy).
/// `s` es la escala del módulo (1.0 llena la casilla) y `nb` dice si hay módulos oscuros
/// arriba, abajo, a la izquierda y a la derecha (para las formas que se unen entre sí).
fn module_prim(shape: ModuleShape, s: f32, fx: f32, fy: f32, nb: [bool; 4]) -> Prim {
    let inset = (1.0 - s) * 0.5;
    let (cx, cy) = (fx + 0.5, fy + 0.5);
    let [t, b, l, r] = nb;
    match shape {
        ModuleShape::Square => rr(fx + inset, fy + inset, s, s, 0.0),
        ModuleShape::Rounded => rr(fx + inset, fy + inset, s, s, 0.32 * s),
        ModuleShape::Circle => Prim::Circle { cx, cy, r: 0.5 * s },
        ModuleShape::SmallDots => Prim::Circle { cx, cy, r: 0.36 * s },
        ModuleShape::Liquid => {
            // Se redondea una esquina solo si no hay vecino en ninguno de sus dos lados:
            // así los grupos de módulos parecen gotas unidas.
            let rad = 0.5 * s;
            let c = |a: bool, b: bool| if !a && !b { rad } else { 0.0 };
            let x0 = if l { fx } else { fx + inset };
            let x1 = if r { fx + 1.0 } else { fx + 1.0 - inset };
            let y0 = if t { fy } else { fy + inset };
            let y1 = if b { fy + 1.0 } else { fy + 1.0 - inset };
            Prim::RRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0, r: [c(t, l), c(t, r), c(b, r), c(b, l)] }
        }
        ModuleShape::Diamond => diamond(cx, cy, 0.5 * s + 0.04),
        ModuleShape::VBars => {
            let y0 = if t { fy } else { fy + inset * 0.5 };
            let y1 = if b { fy + 1.0 } else { fy + 1.0 - inset * 0.5 };
            let rt = if t { 0.0 } else { 0.5 * s };
            let rb = if b { 0.0 } else { 0.5 * s };
            Prim::RRect { x: fx + inset, y: y0, w: s, h: y1 - y0, r: [rt, rt, rb, rb] }
        }
        ModuleShape::HBars => {
            let x0 = if l { fx } else { fx + inset * 0.5 };
            let x1 = if r { fx + 1.0 } else { fx + 1.0 - inset * 0.5 };
            let rl = if l { 0.0 } else { 0.5 * s };
            let rr_ = if r { 0.0 } else { 0.5 * s };
            Prim::RRect { x: x0, y: fy + inset, w: x1 - x0, h: s, r: [rl, rr_, rr_, rl] }
        }
        ModuleShape::Star => star(cx, cy, 0.62 * s, 0.3 * s),
        ModuleShape::Plus => plus(cx, cy, 0.52 * s, 0.22 * s),
        ModuleShape::Heart => heart(cx, cy, s),
        ModuleShape::Hexagon => hexagon(cx, cy, 0.58 * s),
        ModuleShape::Petal => {
            let r = 0.5 * s;
            Prim::RRect { x: fx + inset, y: fy + inset, w: s, h: s, r: [r, 0.06, r, 0.06] }
        }
        ModuleShape::Cross => cross(cx, cy, 0.66 * s, 0.2 * s),
        ModuleShape::Mosaic => {
            let m = 0.84 * s;
            rr(cx - m * 0.5, cy - m * 0.5, m, m, 0.14 * m)
        }
        ModuleShape::Drop => {
            let r = 0.5 * s;
            Prim::RRect { x: fx + inset, y: fy + inset, w: s, h: s, r: [r, r, 0.08, r] }
        }
        ModuleShape::Octagon => octagon(fx + inset, fy + inset, s, 0.29 * s),
        // El nodo; las uniones con los vecinos las añade `module_prims`.
        ModuleShape::Network => Prim::Circle { cx, cy, r: 0.36 * s },
        ModuleShape::Organic => {
            // Tamaño "al azar" pero siempre igual para la misma casilla.
            let hsh = ((fx * 73.0).to_bits() ^ (fy * 151.0).to_bits().rotate_left(13)).wrapping_mul(0x9E37_79B1);
            let t = (hsh >> 24) as f32 / 255.0;
            Prim::Circle { cx, cy, r: s * (0.36 + 0.15 * t) }
        }
    }
}

/// Como `module_prim`, pero añade a `out` todas las piezas del módulo (la forma "Red"
/// dibuja además las uniones con los vecinos de la derecha y de abajo).
fn module_prims(shape: ModuleShape, s: f32, fx: f32, fy: f32, nb: [bool; 4], out: &mut Vec<Prim>) {
    out.push(module_prim(shape, s, fx, fy, nb));
    if shape == ModuleShape::Network {
        let (cx, cy) = (fx + 0.5, fy + 0.5);
        let t = 0.26 * s;
        if nb[3] {
            out.push(rr(cx, cy - t * 0.5, 1.0, t, 0.0));
        }
        if nb[1] {
            out.push(rr(cx - t * 0.5, cy, t, 1.0, 0.0));
        }
    }
}

/// Las figuras de un ojo de 7×7 módulos con su esquina en (x, y): el marco (una o varias
/// piezas) y el centro de 3×3. `mx`/`my` reflejan las formas asimétricas.
fn eye_prims(frame: EyeFrame, ball: EyeBall, x: f32, y: f32, mx: bool, my: bool) -> (Vec<Prim>, Vec<Prim>) {
    let fr = |outer: [f32; 4], inner: [f32; 4]| {
        Prim::Ring(
            Box::new(Prim::RRect { x, y, w: 7.0, h: 7.0, r: mirror(outer, mx, my) }),
            Box::new(Prim::RRect { x: x + 1.0, y: y + 1.0, w: 5.0, h: 5.0, r: mirror(inner, mx, my) }),
        )
    };
    let frames = match frame {
        EyeFrame::Square => vec![fr([0.0; 4], [0.0; 4])],
        EyeFrame::Rounded => vec![fr([1.8; 4], [1.0; 4])],
        EyeFrame::ExtraRounded => vec![fr([3.0; 4], [2.1; 4])],
        EyeFrame::Circle => vec![Prim::Ring(
            Box::new(Prim::Circle { cx: x + 3.5, cy: y + 3.5, r: 3.5 }),
            Box::new(Prim::Circle { cx: x + 3.5, cy: y + 3.5, r: 2.5 }),
        )],
        EyeFrame::Leaf => vec![fr([3.2, 0.0, 3.2, 0.0], [2.2, 0.0, 2.2, 0.0])],
        EyeFrame::Drop => vec![fr([3.2, 3.2, 0.0, 3.2], [2.2, 2.2, 0.0, 2.2])],
        EyeFrame::Petal => vec![fr([3.4, 0.7, 0.7, 0.7], [2.4, 0.3, 0.3, 0.3])],
        EyeFrame::Squircle => vec![Prim::Ring(Box::new(squircle(x, y, 7.0)), Box::new(squircle(x + 1.0, y + 1.0, 5.0)))],
        EyeFrame::Shield => vec![Prim::Ring(Box::new(shield(x, y, 7.0)), Box::new(shield(x + 1.0, y + 1.0, 5.0)))],
        EyeFrame::Bevel => vec![Prim::Ring(Box::new(bevel(x, y, 7.0, 2.4, mx, my)), Box::new(bevel(x + 1.0, y + 1.0, 5.0, 1.8, mx, my)))],
        EyeFrame::Octagon => vec![Prim::Ring(
            Box::new(octagon(x, y, 7.0, 2.1)),
            Box::new(octagon(x + 1.0, y + 1.0, 5.0, 1.5)),
        )],
        // Un círculo por cada módulo del borde del ojo.
        EyeFrame::Dotted => {
            let mut v = Vec::with_capacity(24);
            for i in 0..7 {
                for j in 0..7 {
                    if i == 0 || j == 0 || i == 6 || j == 6 {
                        v.push(Prim::Circle { cx: x + i as f32 + 0.5, cy: y + j as f32 + 0.5, r: 0.5 });
                    }
                }
            }
            v
        }
    };
    let (bx, by) = (x + 2.0, y + 2.0);
    let sq = |r: [f32; 4]| Prim::RRect { x: bx, y: by, w: 3.0, h: 3.0, r: mirror(r, mx, my) };
    let (bcx, bcy) = (bx + 1.5, by + 1.5);
    let ball = match ball {
        // Nueve puntos (uno por módulo del centro).
        EyeBall::Dots => {
            let mut v = Vec::with_capacity(9);
            for i in 0..3 {
                for j in 0..3 {
                    v.push(Prim::Circle { cx: bx + i as f32 + 0.5, cy: by + j as f32 + 0.5, r: 0.47 });
                }
            }
            return (frames, v);
        }
        EyeBall::Plus => plus(bcx, bcy, 1.62, 0.6),
        EyeBall::Squircle => squircle(bx, by, 3.0),
        EyeBall::Shield => shield(bx, by, 3.0),
        EyeBall::Bevel => bevel(bx, by, 3.0, 1.1, mx, my),
        EyeBall::Grid4 => {
            let v = vec![
                rr(bx, by, 1.42, 1.42, 0.35),
                rr(bx + 1.58, by, 1.42, 1.42, 0.35),
                rr(bx, by + 1.58, 1.42, 1.42, 0.35),
                rr(bx + 1.58, by + 1.58, 1.42, 1.42, 0.35),
            ];
            return (frames, v);
        }
        EyeBall::Flower => {
            // Flor de seis pétalos: el radio sube y baja con el ángulo.
            let mut v = Vec::with_capacity(60);
            for k in 0..60 {
                let a = k as f32 / 60.0 * std::f32::consts::TAU;
                let r = 1.18 + 0.48 * (6.0 * a).cos();
                v.push((bcx + r * a.cos(), bcy + r * a.sin()));
            }
            Prim::Poly(v)
        }
        EyeBall::Square => sq([0.0; 4]),
        EyeBall::Rounded => sq([0.8; 4]),
        EyeBall::Circle => Prim::Circle { cx: bx + 1.5, cy: by + 1.5, r: 1.5 },
        EyeBall::Leaf => sq([1.5, 0.0, 1.5, 0.0]),
        EyeBall::Drop => sq([1.5, 1.5, 0.0, 1.5]),
        EyeBall::Diamond => diamond(bx + 1.5, by + 1.5, 1.85),
        EyeBall::Star => star(bx + 1.5, by + 1.5, 2.0, 0.95),
        EyeBall::Heart => heart(bx + 1.5, by + 1.5, 3.4),
        EyeBall::Hexagon => hexagon(bx + 1.5, by + 1.5, 1.72),
        EyeBall::Octagon => octagon(bx, by, 3.0, 0.9),
    };
    (frames, vec![ball])
}

/// Dibuja unas figuras en blanco sobre fondo transparente (para los iconos de la interfaz,
/// que luego se tiñen del color del tema).
fn icon_from(prims: Vec<Prim>, w: f32, font: &ab_glyph::FontArc, px: u32) -> RgbaImage {
    let scene = Scene {
        w,
        h: w,
        layers: vec![Layer { prims, fill: Fill::solid([255, 255, 255, 255]), gbox: (0.0, 0.0, w, w) }],
        logo_box: None,
        logo_round: false,
        text: None,
        qr_origin: (0.0, 0.0),
        qr_size: 1,
    };
    rasterize(&scene, None, font, px)
}

/// El logo de Super QR (imagen cuadrada de 1024 px que diseñó la autora de la app).
const BRAND_LOGO: &[u8] = include_bytes!("../assets/brand/super-qr.jpg");

/// El icono de la aplicación: el logo de Super QR con las esquinas redondeadas. Se usa
/// para la ventana, la barra de la app, los instaladores y las apps de móvil.
pub fn app_icon(px: u32) -> RgbaImage {
    icon_impl(px, false)
}

/// Como `app_icon`, pero `full` llena todo el cuadrado sin esquinas transparentes (iOS
/// redondea él mismo las esquinas y no admite transparencia).
fn icon_impl(px: u32, full: bool) -> RgbaImage {
    let px = px.max(1);
    let logo = image::load_from_memory(BRAND_LOGO).expect("logo interno").to_rgba8();
    if full {
        return image::imageops::resize(&logo, px, px, image::imageops::FilterType::Lanczos3);
    }
    // Un pequeño margen y esquinas redondeadas (como los iconos de escritorio y Android).
    let margin = (px as f32 * 0.025).round() as u32;
    let inner = px.saturating_sub(margin * 2).max(1);
    let small = image::imageops::resize(&logo, inner, inner, image::imageops::FilterType::Lanczos3);
    let mut out = RgbaImage::new(px, px);
    let r = inner as f32 * 0.225;
    let n = inner as f32;
    for (x, y, p) in small.enumerate_pixels() {
        // Distancia al borde del cuadrado redondeado, con medio píxel de suavizado.
        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
        let dx = (r - cx).max(cx - (n - r)).max(0.0);
        let dy = (r - cy).max(cy - (n - r)).max(0.0);
        let d = (dx * dx + dy * dy).sqrt() - r;
        let cover = (0.5 - d).clamp(0.0, 1.0);
        if cover > 0.0 {
            let mut q = *p;
            q[3] = (q[3] as f32 * cover).round() as u8;
            out.put_pixel(x + margin, y + margin, q);
        }
    }
    out
}

/// Escribe todos los iconos que necesitan los instaladores en una carpeta:
/// `icon.png` (1024 px), `icon.ico` (Windows, varios tamaños), los `mipmap-*` de Android
/// y los iconos de iOS. Se usa con `super-qr --exportar-iconos <carpeta>`.
pub fn export_icons(dir: &std::path::Path) -> Result<(), String> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let e = |x: image::ImageError| x.to_string();
    std::fs::create_dir_all(dir).map_err(|x| x.to_string())?;
    app_icon(1024).save(dir.join("icon.png")).map_err(e)?;
    // Windows: un .ico con varios tamaños.
    let mut frames = Vec::new();
    for s in [16u32, 24, 32, 48, 64, 128, 256] {
        let img = app_icon(s);
        frames.push(IcoFrame::as_png(img.as_raw(), s, s, image::ExtendedColorType::Rgba8).map_err(e)?);
    }
    let file = std::fs::File::create(dir.join("icon.ico")).map_err(|x| x.to_string())?;
    IcoEncoder::new(file).encode_images(&frames).map_err(e)?;
    // Android: res/mipmap-*/ic_launcher.png
    for (name, s) in [("mdpi", 48u32), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)] {
        let d = dir.join("android").join("res").join(format!("mipmap-{name}"));
        std::fs::create_dir_all(&d).map_err(|x| x.to_string())?;
        app_icon(s).save(d.join("ic_launcher.png")).map_err(e)?;
    }
    // iOS: iconos de la pantalla de inicio (iPhone y iPad).
    let d = dir.join("ios");
    std::fs::create_dir_all(&d).map_err(|x| x.to_string())?;
    for (name, s) in [("AppIcon60x60@2x", 120u32), ("AppIcon60x60@3x", 180), ("AppIcon76x76@2x~ipad", 152), ("AppIcon83.5x83.5@2x~ipad", 167)] {
        icon_impl(s, true).save(d.join(format!("{name}.png"))).map_err(e)?;
    }
    Ok(())
}

/// Icono de una forma de módulo: un pequeño trozo de patrón de 4×4.
pub fn module_icon(shape: ModuleShape, font: &ab_glyph::FontArc, px: u32) -> RgbaImage {
    const P: [[u8; 4]; 4] = [[1, 1, 0, 1], [1, 0, 0, 1], [0, 1, 1, 1], [1, 1, 0, 0]];
    let on = |x: i32, y: i32| x >= 0 && y >= 0 && x < 4 && y < 4 && P[y as usize][x as usize] == 1;
    let mut prims = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            if on(x, y) {
                let nb = [on(x, y - 1), on(x, y + 1), on(x - 1, y), on(x + 1, y)];
                module_prims(shape, 0.92, 0.3 + x as f32, 0.3 + y as f32, nb, &mut prims);
            }
        }
    }
    icon_from(prims, 4.6, font, px)
}

/// Icono del marco de un ojo (con un centro cuadrado).
pub fn eye_frame_icon(frame: EyeFrame, font: &ab_glyph::FontArc, px: u32) -> RgbaImage {
    let (mut prims, _) = eye_prims(frame, EyeBall::Square, 0.6, 0.6, false, false);
    prims.push(Prim::RRect { x: 2.6, y: 2.6, w: 3.0, h: 3.0, r: [0.0; 4] });
    icon_from(prims, 8.2, font, px)
}

/// Icono del centro de un ojo (solo el centro, más grande).
pub fn eye_ball_icon(ball: EyeBall, font: &ab_glyph::FontArc, px: u32) -> RgbaImage {
    let (_, b) = eye_prims(EyeFrame::Square, ball, -1.4, -1.4, false, false);
    icon_from(b, 4.2, font, px)
}

/// Convierte un código QR y un estilo en una escena lista para dibujar.
///
/// Orden de las capas (de abajo arriba): fondo, marco, módulos, marcos de los ojos,
/// centros de los ojos y fondo del logo. El logo y el texto se añaden al pintar.
pub fn build_scene(qr: &QrResult, style: &Style, rules: &Rules, has_logo: bool) -> Scene {
    let n = qr.size as f32;
    let q = rules.quiet_zone as f32;
    let qb = n + 2.0 * q;
    let ts = style.frame_text_size * qb;
    let text_on = !style.frame_text.trim().is_empty();
    // Las etiquetas y la burbuja sin texto no tienen sentido: se quitan.
    let needs_text = matches!(style.frame, FrameStyle::LabelBottom | FrameStyle::LabelTop | FrameStyle::Bubble);
    let frame = if needs_text && !text_on { FrameStyle::None } else { style.frame };

    let (w, h, ox, oy);
    let mut frame_prims: Vec<Prim> = Vec::new();
    let mut text: Option<TextSpec> = None;
    match frame {
        FrameStyle::None => {
            w = qb;
            h = qb;
            ox = q;
            oy = q;
        }
        FrameStyle::LabelBottom | FrameStyle::LabelTop => {
            let gap = (q * 0.5).max(1.0);
            let bh = ts * 1.9;
            let margin = (q * 0.7).max(1.0);
            w = qb;
            let bx = q.max(1.0).min(qb * 0.2);
            let bw = w - 2.0 * bx;
            let by;
            if frame == FrameStyle::LabelBottom {
                ox = q;
                oy = q;
                by = q + n + gap;
                h = by + bh + margin;
            } else {
                by = margin;
                ox = q;
                oy = margin + bh + gap;
                h = oy + n + q;
            }
            frame_prims.push(rr(bx, by, bw, bh, bh * 0.32));
            text = Some(TextSpec {
                text: style.frame_text.trim().to_string(),
                cx: bx + bw * 0.5,
                cy: by + bh * 0.5,
                size: ts,
                max_w: bw * 0.9,
                color: style.frame_text_color,
            });
        }
        FrameStyle::Border => {
            let bw = style.frame_width.max(0.3);
            let tb = if text_on { ts * 1.9 } else { 0.0 };
            w = qb + 2.0 * bw;
            h = qb + 2.0 * bw + tb;
            ox = bw + q;
            oy = bw + q;
            let ir = (style.bg_radius - bw * 0.5).max(0.0);
            frame_prims.push(Prim::Ring(
                Box::new(rr(0.0, 0.0, w, h, style.bg_radius)),
                Box::new(rr(bw, bw, qb, qb, ir)),
            ));
            if text_on {
                text = Some(TextSpec {
                    text: style.frame_text.trim().to_string(),
                    cx: w * 0.5,
                    cy: bw + qb + (tb + bw) * 0.5,
                    size: ts,
                    max_w: w * 0.88,
                    color: style.frame_text_color,
                });
            }
        }
        FrameStyle::Bubble => {
            // Como la etiqueta de abajo, pero en forma de pastilla con un pico hacia el código.
            let gap = (q * 0.5).max(1.0) + 0.9;
            let bh = ts * 1.9;
            let margin = (q * 0.7).max(1.0);
            w = qb;
            ox = q;
            oy = q;
            let bx = q.max(1.0).min(qb * 0.2);
            let bw = w - 2.0 * bx;
            let by = q + n + gap;
            h = by + bh + margin;
            frame_prims.push(rr(bx, by, bw, bh, bh * 0.5));
            let (cx, pw) = (w * 0.5, 1.5);
            frame_prims.push(Prim::Poly(vec![(cx - pw, by + 0.3), (cx, by - 1.15), (cx + pw, by + 0.3)]));
            text = Some(TextSpec {
                text: style.frame_text.trim().to_string(),
                cx: bx + bw * 0.5,
                cy: by + bh * 0.5,
                size: ts,
                max_w: bw * 0.86,
                color: style.frame_text_color,
            });
        }
        FrameStyle::Visor => {
            // Esquinas de visor por fuera de la zona silenciosa; el texto (opcional) va
            // debajo con el color del marco.
            let e = (q * 0.25).max(1.6);
            let tb = if text_on { ts * 1.8 } else { 0.0 };
            w = qb + 2.0 * e;
            h = qb + 2.0 * e + tb;
            ox = e + q;
            oy = e + q;
            let t = 0.9;
            let len = (qb * 0.2).max(3.0);
            let (x0, y0, x1, y1) = (e * 0.35, e * 0.35, w - e * 0.35, qb + 2.0 * e - e * 0.35);
            for (cx, cy, sx, sy) in [(x0, y0, 1.0, 1.0), (x1, y0, -1.0, 1.0), (x0, y1, 1.0, -1.0), (x1, y1, -1.0, -1.0)] {
                let hx = if sx > 0.0 { cx } else { cx - len };
                let hy = if sy > 0.0 { cy } else { cy - t };
                frame_prims.push(rr(hx, hy, len, t, t * 0.5));
                let vx = if sx > 0.0 { cx } else { cx - t };
                let vy = if sy > 0.0 { cy } else { cy - len };
                frame_prims.push(rr(vx, vy, t, len, t * 0.5));
            }
            if text_on {
                text = Some(TextSpec {
                    text: style.frame_text.trim().to_string(),
                    cx: w * 0.5,
                    cy: qb + 2.0 * e + tb * 0.42,
                    size: ts,
                    max_w: w * 0.85,
                    color: style.frame_color,
                });
            }
        }
        FrameStyle::Polaroid => {
            // Borde fino arriba y a los lados y una franja ancha abajo, como una foto.
            let b = (q * 0.35).max(1.4);
            let bottom = if text_on { ts * 3.2 } else { b * 2.6 };
            w = qb + 2.0 * b;
            h = qb + b + bottom;
            ox = b + q;
            oy = b + q;
            frame_prims.push(Prim::Ring(
                Box::new(rr(0.0, 0.0, w, h, style.bg_radius.min(1.5))),
                Box::new(rr(b, b, qb, qb, 0.3)),
            ));
            if text_on {
                text = Some(TextSpec {
                    text: style.frame_text.trim().to_string(),
                    cx: w * 0.5,
                    cy: b + qb + bottom * 0.5,
                    size: ts * 1.05,
                    max_w: w * 0.85,
                    color: style.frame_text_color,
                });
            }
        }
    }

    let mut layers = Vec::new();
    // Fondo
    if style.bg.mode != FillMode::Transparent {
        layers.push(Layer {
            prims: vec![rr(0.0, 0.0, w, h, style.bg_radius)],
            fill: style.bg.clone(),
            gbox: (0.0, 0.0, w, h),
        });
    }
    if !frame_prims.is_empty() {
        layers.push(Layer { prims: frame_prims, fill: Fill::solid(style.frame_color), gbox: (0.0, 0.0, w, h) });
    }

    // Zona despejada para el logo
    let logo_box = if has_logo {
        let side = (style.logo_size.clamp(0.05, 0.4) * n).max(1.0);
        Some((ox + (n - side) * 0.5, oy + (n - side) * 0.5, side))
    } else {
        None
    };
    let cleared = |x: i32, y: i32| -> bool {
        let Some((lx, ly, side)) = logo_box else { return false };
        if !style.logo_clear {
            return false;
        }
        let p = style.logo_padding.max(0.0);
        let (cx, cy) = (x as f32 + 0.5 + ox, y as f32 + 0.5 + oy);
        match style.logo_bg {
            LogoBg::Circle => {
                let r = side * 0.5 * std::f32::consts::SQRT_2.min(1.15) + p;
                let (mx, my) = (lx + side * 0.5, ly + side * 0.5);
                ((cx - mx).powi(2) + (cy - my).powi(2)).sqrt() < r
            }
            _ => cx > lx - p && cx < lx + side + p && cy > ly - p && cy < ly + side + p,
        }
    };

    let size = qr.size;
    let on = |x: i32, y: i32| -> bool { qr.get(x, y) && !qr.in_eye(x, y) && !cleared(x, y) };

    let s = style.module_scale.clamp(0.4, 1.0);
    let mut mods = Vec::new();
    for y in 0..size {
        for x in 0..size {
            if !on(x, y) {
                continue;
            }
            // Vecinos (arriba, abajo, izquierda, derecha): las formas "conectadas" los necesitan.
            let nb = [on(x, y - 1), on(x, y + 1), on(x - 1, y), on(x + 1, y)];
            module_prims(style.module_shape, s, ox + x as f32, oy + y as f32, nb, &mut mods);
        }
    }
    let qbox = (ox, oy, n, n);
    layers.push(Layer { prims: mods, fill: style.fg.clone(), gbox: qbox });

    // Ojos (los tres patrones de posición de las esquinas). El de arriba a la derecha y el de
    // abajo a la izquierda se reflejan para que las formas asimétricas "miren" hacia fuera.
    let mut frames = Vec::new();
    let mut balls = Vec::new();
    let eyes = [(0.0, 0.0, false, false), (n - 7.0, 0.0, true, false), (0.0, n - 7.0, false, true)];
    for &(ex, ey, mx, my) in &eyes {
        let (f, b) = eye_prims(style.eye_frame, style.eye_ball, ox + ex, oy + ey, mx, my);
        frames.extend(f);
        balls.extend(b);
    }
    let (ff, bf) = if style.eyes_custom {
        (Fill::solid(style.eye_frame_color), Fill::solid(style.eye_ball_color))
    } else {
        (style.fg.clone(), style.fg.clone())
    };
    layers.push(Layer { prims: frames, fill: ff, gbox: qbox });
    layers.push(Layer { prims: balls, fill: bf, gbox: qbox });

    // Fondo del logo
    if let Some((lx, ly, side)) = logo_box {
        let p = style.logo_padding.max(0.0) * 0.6;
        let prim = match style.logo_bg {
            LogoBg::None => None,
            LogoBg::Square => Some(rr(lx - p, ly - p, side + 2.0 * p, side + 2.0 * p, 0.0)),
            LogoBg::Rounded => Some(rr(lx - p, ly - p, side + 2.0 * p, side + 2.0 * p, (side + 2.0 * p) * 0.22)),
            LogoBg::Circle => Some(Prim::Circle {
                cx: lx + side * 0.5,
                cy: ly + side * 0.5,
                r: side * 0.5 * 1.15 + p,
            }),
        };
        if let Some(prim) = prim {
            layers.push(Layer { prims: vec![prim], fill: Fill::solid(style.logo_bg_color), gbox: qbox });
        }
    }

    // El logo con fondo circular se encoge un poco para quedar dentro del círculo.
    let logo_box = logo_box.map(|(lx, ly, side)| {
        if style.logo_bg == LogoBg::Circle {
            let k = 0.84;
            let ns = side * k;
            (lx + (side - ns) * 0.5, ly + (side - ns) * 0.5, ns)
        } else {
            (lx, ly, side)
        }
    });

    Scene { w, h, layers, logo_box, logo_round: style.logo_round, text, qr_origin: (ox, oy), qr_size: size }
}

// ---------------------------------------------------------------- rasterizado

/// Mezcla dos colores (t = 0 → `a`, t = 1 → `b`) y lo devuelve en 0..1.
fn lerp_color(a: Rgba, b: Rgba, t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    let mut o = [0.0; 4];
    for i in 0..4 {
        o[i] = (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) / 255.0;
    }
    o
}

struct Sampler {
    fill: Fill,
    cx: f32,
    cy: f32,
    dx: f32,
    dy: f32,
    ext: f32,
}

impl Sampler {
    fn new(fill: &Fill, g: (f32, f32, f32, f32)) -> Self {
        let a = fill.angle.to_radians();
        let (dx, dy) = (a.cos(), a.sin());
        let ext = match fill.mode {
            FillMode::Radial => (g.2 * g.2 + g.3 * g.3).sqrt() * 0.5,
            _ => (g.2 * dx).abs() + (g.3 * dy).abs(),
        };
        Self { fill: fill.clone(), cx: g.0 + g.2 * 0.5, cy: g.1 + g.3 * 0.5, dx, dy, ext: ext.max(1e-3) }
    }
    fn at(&self, x: f32, y: f32) -> [f32; 4] {
        match self.fill.mode {
            FillMode::Solid | FillMode::Transparent => lerp_color(self.fill.c1, self.fill.c1, 0.0),
            FillMode::Linear => {
                let t = ((x - self.cx) * self.dx + (y - self.cy) * self.dy) / self.ext + 0.5;
                lerp_color(self.fill.c1, self.fill.c2, t)
            }
            FillMode::Radial => {
                let t = ((x - self.cx).powi(2) + (y - self.cy).powi(2)).sqrt() / self.ext;
                lerp_color(self.fill.c1, self.fill.c2, t)
            }
        }
    }
}

/// Lienzo de una franja horizontal de la imagen (filas `y0 .. y0 + h`), en coma flotante y
/// con el color premultiplicado, donde se van mezclando las capas.
struct Canvas {
    w: usize,
    h: usize,
    y0: usize,
    px: Vec<[f32; 4]>,
}

impl Canvas {
    #[inline]
    fn blend(&mut self, i: usize, c: [f32; 4], cov: f32) {
        let a = c[3] * cov;
        if a <= 0.0 {
            return;
        }
        let d = &mut self.px[i];
        let k = 1.0 - a;
        d[0] = c[0] * a + d[0] * k;
        d[1] = c[1] * a + d[1] * k;
        d[2] = c[2] * a + d[2] * k;
        d[3] = a + d[3] * k;
    }

    /// Mezcla un color en la posición global (x, y) si cae dentro de la franja.
    #[inline]
    fn blend_at(&mut self, x: i64, y: i64, c: [f32; 4], cov: f32) {
        if x < 0 || (x as usize) >= self.w || y < self.y0 as i64 || y >= (self.y0 + self.h) as i64 {
            return;
        }
        let i = (y as usize - self.y0) * self.w + x as usize;
        self.blend(i, c, cov);
    }

    /// Pasa la franja a bytes RGBA (sin premultiplicar).
    fn write_rgba(&self, out: &mut [u8]) {
        for (p, o) in self.px.iter().zip(out.chunks_exact_mut(4)) {
            let a = p[3].clamp(0.0, 1.0);
            if a > 0.0 {
                let inv = 255.0 / a;
                o[0] = (p[0] * inv + 0.5).clamp(0.0, 255.0) as u8;
                o[1] = (p[1] * inv + 0.5).clamp(0.0, 255.0) as u8;
                o[2] = (p[2] * inv + 0.5).clamp(0.0, 255.0) as u8;
                o[3] = (a * 255.0 + 0.5) as u8;
            } else {
                o.copy_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
}

/// Lo que comparten todas las franjas: la escena, la escala, los recuadros de cada figura en
/// píxeles (calculados una sola vez) y el logo ya reducido a su tamaño final.
struct RasterJob<'a> {
    scene: &'a Scene,
    font: &'a ab_glyph::FontArc,
    scale: f32,
    w: usize,
    /// Por capa: el recuadro (x0, y0, x1, y1) en píxeles de cada figura.
    boxes: Vec<Vec<(usize, usize, usize, usize)>>,
    /// Logo a su tamaño final y su esquina en píxeles.
    logo: Option<(RgbaImage, i64, i64)>,
}

impl RasterJob<'_> {
    /// Dibuja las filas `y0 .. y1` y deja los bytes RGBA en `out`.
    fn render_band(&self, y0: usize, y1: usize, out: &mut [u8]) {
        let (w, scale) = (self.w, self.scale);
        let bh = y1 - y0;
        let mut cv = Canvas { w, h: bh, y0, px: vec![[0.0; 4]; w * bh] };
        let mut mask = vec![0.0f32; w * bh];

        for (layer, boxes) in self.scene.layers.iter().zip(&self.boxes) {
            // Recuadro de lo que esta capa ha tocado dentro de la franja.
            let (mut bx0, mut by0, mut bx1, mut by1) = (w, y1, 0usize, y0);
            for (p, &(x0, py0, x1, py1)) in layer.prims.iter().zip(boxes) {
                let (ya, yb) = (py0.max(y0), py1.min(y1));
                if ya >= yb || x0 >= x1 {
                    continue;
                }
                bx0 = bx0.min(x0);
                bx1 = bx1.max(x1);
                by0 = by0.min(ya);
                by1 = by1.max(yb);
                for yy in ya..yb {
                    let uy = (yy as f32 + 0.5) / scale;
                    let row = (yy - y0) * w;
                    for xx in x0..x1 {
                        let ux = (xx as f32 + 0.5) / scale;
                        // Cobertura del píxel según su distancia (en píxeles) al borde.
                        let c = (0.5 - p.sd(ux, uy) * scale).clamp(0.0, 1.0);
                        if c > 0.0 {
                            let m = &mut mask[row + xx];
                            *m = (*m + c).min(1.0);
                        }
                    }
                }
            }
            if bx0 >= bx1 || by0 >= by1 {
                continue;
            }
            let sampler = Sampler::new(&layer.fill, layer.gbox);
            let solid = matches!(layer.fill.mode, FillMode::Solid | FillMode::Transparent).then(|| sampler.at(0.0, 0.0));
            for yy in by0..by1 {
                let uy = (yy as f32 + 0.5) / scale;
                let row = (yy - y0) * w;
                for xx in bx0..bx1 {
                    let i = row + xx;
                    let m = mask[i];
                    if m > 0.0 {
                        let c = match solid {
                            Some(c) => c,
                            None => sampler.at((xx as f32 + 0.5) / scale, uy),
                        };
                        cv.blend(i, c, m);
                        mask[i] = 0.0;
                    }
                }
            }
        }

        // Logo (solo sus filas dentro de la franja).
        if let Some((img, lx, ly)) = &self.logo {
            let (iw, ih) = (img.width() as i64, img.height() as i64);
            let ya = (y0 as i64).max(*ly);
            let yb = (y1 as i64).min(ly + ih);
            for y in ya..yb {
                for x in 0..iw {
                    let p = img.get_pixel(x as u32, (y - ly) as u32);
                    if p[3] == 0 {
                        continue;
                    }
                    let c = [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0];
                    cv.blend_at(lx + x, y, c, 1.0);
                }
            }
        }

        // Texto del marco.
        if let Some(t) = &self.scene.text {
            draw_text(&mut cv, self.font, t, scale);
        }

        cv.write_rgba(out);
    }
}

/// Pinta una escena en una imagen de `px_width` píxeles de ancho (el alto sale de la
/// proporción de la escena).
///
/// La imagen se divide en franjas horizontales que se dibujan a la vez en todos los núcleos
/// del procesador; cada franja usa poca memoria, así que una imagen de 4096 px ya no
/// necesita cientos de megas.
pub fn rasterize(scene: &Scene, logo: Option<&RgbaImage>, font: &ab_glyph::FontArc, px_width: u32) -> RgbaImage {
    let scale = px_width as f32 / scene.w;
    let w = px_width.max(1) as usize;
    let h = ((scene.h * scale).round() as usize).max(1);

    // Recuadros de las figuras en píxeles (con un píxel de margen para el borde suave).
    let boxes = scene
        .layers
        .iter()
        .map(|layer| {
            layer
                .prims
                .iter()
                .map(|p| {
                    let b = p.bounds();
                    let x0 = ((b.0 * scale).floor() as i64 - 1).clamp(0, w as i64) as usize;
                    let y0 = ((b.1 * scale).floor() as i64 - 1).clamp(0, h as i64) as usize;
                    let x1 = ((b.2 * scale).ceil() as i64 + 1).clamp(0, w as i64) as usize;
                    let y1 = ((b.3 * scale).ceil() as i64 + 1).clamp(0, h as i64) as usize;
                    (x0, y0, x1, y1)
                })
                .collect()
        })
        .collect();

    // El logo se reduce una sola vez para todas las franjas.
    let logo = match (logo, scene.logo_box) {
        (Some(img), Some((lx, ly, side))) => {
            let box_px = (side * scale).max(1.0);
            let (iw, ih) = (img.width() as f32, img.height() as f32);
            let k = box_px / iw.max(ih);
            let tw = ((iw * k).round() as u32).max(1);
            let th = ((ih * k).round() as u32).max(1);
            let mut resized = image::imageops::resize(img, tw, th, image::imageops::FilterType::Triangle);
            if scene.logo_round {
                resized = round_mask(&resized);
            }
            let x0 = (lx * scale + (box_px - tw as f32) * 0.5).round() as i64;
            let y0 = (ly * scale + (box_px - th as f32) * 0.5).round() as i64;
            Some((resized, x0, y0))
        }
        _ => None,
    };

    let job = RasterJob { scene, font, scale, w, boxes, logo };
    let mut out = vec![0u8; w * h * 4];

    // Imágenes pequeñas (iconos, miniaturas): de una vez, sin hilos.
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(16);
    if w * h < 160_000 || threads <= 1 {
        job.render_band(0, h, &mut out);
    } else {
        // Varias franjas por hilo para repartir bien el trabajo (las zonas con texto o
        // muchas figuras tardan más).
        let band_h = h.div_ceil(threads * 4).max(16);
        let mut per_thread: Vec<Vec<(usize, &mut [u8])>> = (0..threads).map(|_| Vec::new()).collect();
        for (i, chunk) in out.chunks_mut(band_h * w * 4).enumerate() {
            per_thread[i % threads].push((i * band_h, chunk));
        }
        let job = &job;
        std::thread::scope(|s| {
            for bands in per_thread {
                s.spawn(move || {
                    for (y0, chunk) in bands {
                        let y1 = y0 + chunk.len() / (w * 4);
                        job.render_band(y0, y1, chunk);
                    }
                });
            }
        });
    }
    RgbaImage::from_raw(w as u32, h as u32, out).expect("tamaño de imagen")
}

/// Escribe el texto del marco centrado (se encoge si no cabe). Solo pinta las filas que
/// caen dentro de la franja del lienzo.
fn draw_text(cv: &mut Canvas, font: &ab_glyph::FontArc, t: &TextSpec, scale: f32) {
    use ab_glyph::{Font, Glyph, PxScale, ScaleFont};
    let measure = |px: f32| -> f32 {
        let sf = font.as_scaled(PxScale::from(px));
        let mut w = 0.0;
        let mut prev = None;
        for c in t.text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                w += sf.kern(p, id);
            }
            w += sf.h_advance(id);
            prev = Some(id);
        }
        w
    };
    let mut px = t.size * scale * 1.12;
    let maxw = t.max_w * scale;
    let tw = measure(px);
    if tw > maxw && tw > 0.0 {
        px *= maxw / tw;
    }
    // Si el texto no toca esta franja, no hay nada que hacer.
    let (top, bottom) = (t.cy * scale - px, t.cy * scale + px);
    if bottom < cv.y0 as f32 || top > (cv.y0 + cv.h) as f32 {
        return;
    }
    let tw = measure(px);
    let sf = font.as_scaled(PxScale::from(px));
    let cap = font.outline_glyph(sf.scaled_glyph('H')).map(|g| g.px_bounds().height()).unwrap_or(px * 0.7);
    let baseline = t.cy * scale + cap * 0.5;
    let mut x = t.cx * scale - tw * 0.5;
    let col = [t.color[0] as f32 / 255.0, t.color[1] as f32 / 255.0, t.color[2] as f32 / 255.0, t.color[3] as f32 / 255.0];
    let mut prev = None;
    for c in t.text.chars() {
        let id = sf.glyph_id(c);
        if let Some(p) = prev {
            x += sf.kern(p, id);
        }
        let g: Glyph = id.with_scale_and_position(PxScale::from(px), ab_glyph::point(x, baseline));
        if let Some(og) = font.outline_glyph(g) {
            let b = og.px_bounds();
            og.draw(|gx, gy, cov| {
                cv.blend_at(b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64, col, cov.min(1.0));
            });
        }
        x += sf.h_advance(id);
        prev = Some(id);
    }
}

// ---------------------------------------------------------------- SVG

/// Número corto para el SVG (sin ceros de más).
fn f(v: f32) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Añade la figura al trazado SVG (`d="..."`).
fn path_of(p: &Prim, out: &mut String) {
    match p {
        Prim::RRect { x, y, w, h, r } => {
            let lim = (w * 0.5).min(h * 0.5);
            let r: Vec<f32> = r.iter().map(|v| v.clamp(0.0, lim)).collect();
            let (x, y, w, h) = (*x, *y, *w, *h);
            out.push_str(&format!("M{} {}", f(x + r[0]), f(y)));
            out.push_str(&format!("H{}", f(x + w - r[1])));
            if r[1] > 0.0 {
                out.push_str(&format!("A{0} {0} 0 0 1 {1} {2}", f(r[1]), f(x + w), f(y + r[1])));
            }
            out.push_str(&format!("V{}", f(y + h - r[2])));
            if r[2] > 0.0 {
                out.push_str(&format!("A{0} {0} 0 0 1 {1} {2}", f(r[2]), f(x + w - r[2]), f(y + h)));
            }
            out.push_str(&format!("H{}", f(x + r[3])));
            if r[3] > 0.0 {
                out.push_str(&format!("A{0} {0} 0 0 1 {1} {2}", f(r[3]), f(x), f(y + h - r[3])));
            }
            out.push_str(&format!("V{}", f(y + r[0])));
            if r[0] > 0.0 {
                out.push_str(&format!("A{0} {0} 0 0 1 {1} {2}", f(r[0]), f(x + r[0]), f(y)));
            }
            out.push('Z');
        }
        Prim::Circle { r, .. } if *r <= 0.0 => {}
        Prim::Circle { cx, cy, r } => {
            out.push_str(&format!(
                "M{} {}A{2} {2} 0 1 0 {3} {1}A{2} {2} 0 1 0 {0} {1}Z",
                f(cx - r),
                f(*cy),
                f(*r),
                f(cx + r)
            ));
        }
        Prim::Poly(v) => {
            for (i, (x, y)) in v.iter().enumerate() {
                out.push_str(&format!("{}{} {}", if i == 0 { "M" } else { "L" }, f(*x), f(*y)));
            }
            out.push('Z');
        }
        Prim::Ring(o, i) => {
            path_of(o, out);
            path_of(i, out);
        }
    }
}

fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Codificación base64 (para incrustar el logo dentro del SVG).
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for ch in data.chunks(3) {
        let b = [ch[0], *ch.get(1).unwrap_or(&0), *ch.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if ch.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if ch.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Escribe la escena como un archivo SVG con degradados y el logo incrustado.
pub fn to_svg(scene: &Scene, logo: Option<&RgbaImage>, px_width: u32) -> String {
    let px_h = (scene.h / scene.w * px_width as f32).round();
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\" shape-rendering=\"geometricPrecision\">\n",
        f(scene.w),
        f(scene.h),
        px_width,
        px_h
    );
    let mut defs = String::new();
    let mut body = String::new();
    for (i, layer) in scene.layers.iter().enumerate() {
        if layer.prims.is_empty() {
            continue;
        }
        let fl = &layer.fill;
        let fill_attr = match fl.mode {
            FillMode::Solid | FillMode::Transparent => {
                let mut a = format!("fill=\"{}\"", hex(fl.c1));
                if fl.c1[3] < 255 {
                    a.push_str(&format!(" fill-opacity=\"{}\"", f(fl.c1[3] as f32 / 255.0)));
                }
                a
            }
            FillMode::Linear | FillMode::Radial => {
                let g = layer.gbox;
                let (cx, cy) = (g.0 + g.2 * 0.5, g.1 + g.3 * 0.5);
                let stops = format!(
                    "<stop offset=\"0\" stop-color=\"{}\" stop-opacity=\"{}\"/><stop offset=\"1\" stop-color=\"{}\" stop-opacity=\"{}\"/>",
                    hex(fl.c1),
                    f(fl.c1[3] as f32 / 255.0),
                    hex(fl.c2),
                    f(fl.c2[3] as f32 / 255.0)
                );
                if fl.mode == FillMode::Linear {
                    let a = fl.angle.to_radians();
                    let (dx, dy) = (a.cos(), a.sin());
                    let ext = (g.2 * dx).abs() + (g.3 * dy).abs();
                    defs.push_str(&format!(
                        "<linearGradient id=\"g{i}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{stops}</linearGradient>\n",
                        f(cx - dx * ext * 0.5),
                        f(cy - dy * ext * 0.5),
                        f(cx + dx * ext * 0.5),
                        f(cy + dy * ext * 0.5)
                    ));
                } else {
                    let r = (g.2 * g.2 + g.3 * g.3).sqrt() * 0.5;
                    defs.push_str(&format!(
                        "<radialGradient id=\"g{i}\" gradientUnits=\"userSpaceOnUse\" cx=\"{}\" cy=\"{}\" r=\"{}\">{stops}</radialGradient>\n",
                        f(cx),
                        f(cy),
                        f(r)
                    ));
                }
                format!("fill=\"url(#g{i})\"")
            }
        };
        let mut plain = String::new();
        for p in &layer.prims {
            if let Prim::Ring(..) = p {
                let mut d = String::new();
                path_of(p, &mut d);
                body.push_str(&format!("<path fill-rule=\"evenodd\" {fill_attr} d=\"{d}\"/>\n"));
            } else {
                path_of(p, &mut plain);
            }
        }
        if !plain.is_empty() {
            body.push_str(&format!("<path {fill_attr} d=\"{plain}\"/>\n"));
        }
    }
    if let (Some(img), Some((lx, ly, side))) = (logo, scene.logo_box) {
        let mut png = Vec::new();
        let img = if scene.logo_round { round_mask(img) } else { img.clone() };
        if image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .is_ok()
        {
            body.push_str(&format!(
                "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMidYMid meet\" href=\"data:image/png;base64,{}\"/>\n",
                f(lx),
                f(ly),
                f(side),
                f(side),
                base64(&png)
            ));
        }
    }
    if let Some(t) = &scene.text {
        body.push_str(&format!(
            "<text x=\"{}\" y=\"{}\" font-family=\"Inter, Segoe UI, Roboto, Helvetica, Arial, sans-serif\" font-weight=\"700\" font-size=\"{}\" text-anchor=\"middle\" dominant-baseline=\"central\" fill=\"{}\" textLength=\"{}\" lengthAdjust=\"spacingAndGlyphs\">{}</text>\n",
            f(t.cx),
            f(t.cy),
            f(t.size * 1.12),
            hex(t.color),
            f((t.text.chars().count() as f32 * t.size * 0.78).min(t.max_w)),
            xml_esc(&t.text)
        ));
    }
    if !defs.is_empty() {
        s.push_str("<defs>\n");
        s.push_str(&defs);
        s.push_str("</defs>\n");
    }
    s.push_str(&body);
    s.push_str("</svg>\n");
    s
}

/// Recorta una imagen en círculo (lo de fuera queda transparente, con borde suave).
pub fn round_mask(img: &RgbaImage) -> RgbaImage {
    let mut out = img.clone();
    let (w, h) = (img.width() as f32, img.height() as f32);
    let r = w.min(h) * 0.5;
    for (x, y, p) in out.enumerate_pixels_mut() {
        let d = ((x as f32 + 0.5 - w * 0.5).powi(2) + (y as f32 + 0.5 - h * 0.5).powi(2)).sqrt();
        let k = (r - d + 0.5).clamp(0.0, 1.0);
        p[3] = (p[3] as f32 * k) as u8;
    }
    out
}

/// Iconos listos para poner en el centro del QR (útiles cuando no se tiene un logo).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogoIcon {
    Star,
    Heart,
    Wifi,
    Pin,
    Mail,
    Phone,
    Play,
    Chat,
    Music,
    Globe,
    Link,
    Home,
    User,
    Calendar,
    Camera,
    Cart,
    Gift,
    Coffee,
    Food,
    Info,
    Lock,
    Check,
    Bolt,
    Bell,
    Bookmark,
    Briefcase,
    Book,
    Search,
    Plane,
    Sun,
    Moon,
    Leaf,
    Paw,
    Tag,
    Percent,
}

impl LogoIcon {
    pub const ALL: [LogoIcon; 35] = [
        LogoIcon::Globe,
        LogoIcon::Link,
        LogoIcon::Wifi,
        LogoIcon::Pin,
        LogoIcon::Mail,
        LogoIcon::Phone,
        LogoIcon::Chat,
        LogoIcon::User,
        LogoIcon::Home,
        LogoIcon::Calendar,
        LogoIcon::Camera,
        LogoIcon::Play,
        LogoIcon::Music,
        LogoIcon::Cart,
        LogoIcon::Gift,
        LogoIcon::Coffee,
        LogoIcon::Food,
        LogoIcon::Info,
        LogoIcon::Lock,
        LogoIcon::Check,
        LogoIcon::Bolt,
        LogoIcon::Heart,
        LogoIcon::Star,
        LogoIcon::Bell,
        LogoIcon::Bookmark,
        LogoIcon::Briefcase,
        LogoIcon::Book,
        LogoIcon::Search,
        LogoIcon::Plane,
        LogoIcon::Sun,
        LogoIcon::Moon,
        LogoIcon::Leaf,
        LogoIcon::Paw,
        LogoIcon::Tag,
        LogoIcon::Percent,
    ];
    /// Nombre en español (la interfaz lo traduce).
    pub fn label(self) -> &'static str {
        match self {
            LogoIcon::Star => "Estrella",
            LogoIcon::Heart => "Corazón",
            LogoIcon::Wifi => "Wi-Fi",
            LogoIcon::Pin => "Ubicación",
            LogoIcon::Mail => "Correo",
            LogoIcon::Phone => "Teléfono",
            LogoIcon::Play => "Vídeo",
            LogoIcon::Chat => "Chat",
            LogoIcon::Music => "Música",
            LogoIcon::Globe => "Web",
            LogoIcon::Link => "Enlace",
            LogoIcon::Home => "Casa",
            LogoIcon::User => "Persona",
            LogoIcon::Calendar => "Calendario",
            LogoIcon::Camera => "Cámara",
            LogoIcon::Cart => "Tienda",
            LogoIcon::Gift => "Regalo",
            LogoIcon::Coffee => "Café",
            LogoIcon::Food => "Comida",
            LogoIcon::Info => "Información",
            LogoIcon::Lock => "Candado",
            LogoIcon::Check => "Listo",
            LogoIcon::Bolt => "Rayo",
            LogoIcon::Bell => "Campana",
            LogoIcon::Bookmark => "Marcador",
            LogoIcon::Briefcase => "Maletín",
            LogoIcon::Book => "Libro",
            LogoIcon::Search => "Buscar",
            LogoIcon::Plane => "Avión",
            LogoIcon::Sun => "Sol",
            LogoIcon::Moon => "Luna",
            LogoIcon::Leaf => "Hoja",
            LogoIcon::Paw => "Huella",
            LogoIcon::Tag => "Etiqueta",
            LogoIcon::Percent => "Descuento",
        }
    }
}

/// Un trozo de anillo entre los ángulos `a0` y `a1` (en grados; 0 = derecha, -90 = arriba).
fn arc(cx: f32, cy: f32, r0: f32, r1: f32, a0: f32, a1: f32) -> Prim {
    let steps = 24;
    let mut v = Vec::with_capacity(steps * 2 + 2);
    for k in 0..=steps {
        let a = (a0 + (a1 - a0) * k as f32 / steps as f32).to_radians();
        v.push((cx + r1 * a.cos(), cy + r1 * a.sin()));
    }
    for k in (0..=steps).rev() {
        let a = (a0 + (a1 - a0) * k as f32 / steps as f32).to_radians();
        v.push((cx + r0 * a.cos(), cy + r0 * a.sin()));
    }
    Prim::Poly(v)
}

/// Las figuras blancas de un icono, en un cuadro de 24×24 unidades.
fn icon_glyph(icon: LogoIcon) -> Vec<Prim> {
    match icon {
        LogoIcon::Star => vec![star(12.0, 12.6, 7.4, 3.1)],
        LogoIcon::Heart => vec![heart(12.0, 12.6, 13.5)],
        LogoIcon::Wifi => vec![
            Prim::Circle { cx: 12.0, cy: 16.6, r: 1.6 },
            arc(12.0, 16.6, 3.4, 5.2, -138.0, -42.0),
            arc(12.0, 16.6, 6.6, 8.4, -138.0, -42.0),
        ],
        LogoIcon::Pin => vec![
            Prim::Ring(
                Box::new(Prim::Circle { cx: 12.0, cy: 10.0, r: 5.4 }),
                Box::new(Prim::Circle { cx: 12.0, cy: 10.0, r: 2.2 }),
            ),
            Prim::Poly(vec![(7.4, 12.8), (16.6, 12.8), (12.0, 20.0)]),
        ],
        LogoIcon::Mail => vec![
            Prim::Ring(Box::new(rr(4.8, 7.2, 14.4, 10.0, 1.3)), Box::new(rr(6.2, 8.6, 11.6, 7.2, 0.4))),
            Prim::Poly(vec![(6.0, 8.4), (7.6, 8.4), (12.0, 11.9), (16.4, 8.4), (18.0, 8.4), (12.0, 13.6)]),
        ],
        LogoIcon::Phone => vec![
            Prim::Ring(Box::new(rr(8.0, 4.4, 8.0, 15.2, 1.7)), Box::new(rr(9.3, 6.4, 5.4, 10.0, 0.4))),
        ],
        LogoIcon::Play => vec![Prim::Poly(vec![(9.6, 7.2), (17.6, 12.0), (9.6, 16.8)])],
        LogoIcon::Chat => vec![
            rr(5.2, 6.2, 13.6, 9.8, 3.2),
            Prim::Poly(vec![(8.2, 15.0), (12.0, 15.0), (7.6, 19.4)]),
        ],
        LogoIcon::Music => vec![
            Prim::Circle { cx: 9.6, cy: 16.4, r: 2.5 },
            rr(11.2, 6.2, 1.5, 10.4, 0.2),
            Prim::Poly(vec![(12.5, 6.2), (17.2, 8.2), (17.2, 10.8), (12.5, 9.0)]),
        ],
        // Globo terráqueo: círculo, un meridiano y el ecuador.
        LogoIcon::Globe => vec![
            Prim::Ring(Box::new(Prim::Circle { cx: 12.0, cy: 12.0, r: 7.8 }), Box::new(Prim::Circle { cx: 12.0, cy: 12.0, r: 6.4 })),
            Prim::Ring(Box::new(rr(8.9, 4.4, 6.2, 15.2, 3.1)), Box::new(rr(10.3, 5.8, 3.4, 12.4, 1.7))),
            rr(4.6, 11.3, 14.8, 1.4, 0.4),
        ],
        // Dos eslabones de cadena.
        LogoIcon::Link => vec![
            Prim::Ring(Box::new(rr(3.6, 8.9, 10.0, 6.2, 3.1)), Box::new(rr(5.2, 10.5, 6.8, 3.0, 1.5))),
            Prim::Ring(Box::new(rr(10.4, 8.9, 10.0, 6.2, 3.1)), Box::new(rr(12.0, 10.5, 6.8, 3.0, 1.5))),
        ],
        // Casa con puerta.
        LogoIcon::Home => vec![Prim::Ring(
            Box::new(Prim::Poly(vec![(12.0, 4.4), (20.2, 11.6), (17.8, 11.6), (17.8, 19.4), (6.2, 19.4), (6.2, 11.6), (3.8, 11.6)])),
            Box::new(rr(10.3, 13.8, 3.4, 7.0, 0.6)),
        )],
        LogoIcon::User => vec![Prim::Circle { cx: 12.0, cy: 8.4, r: 3.5 }, rr(5.6, 13.4, 12.8, 6.6, 3.3)],
        LogoIcon::Calendar => vec![
            Prim::Ring(Box::new(rr(4.8, 6.4, 14.4, 13.2, 1.8)), Box::new(rr(6.4, 10.6, 11.2, 7.4, 0.6))),
            rr(7.8, 4.2, 1.8, 4.2, 0.9),
            rr(14.4, 4.2, 1.8, 4.2, 0.9),
            rr(8.0, 12.2, 2.4, 2.2, 0.4),
            rr(11.0, 12.2, 2.4, 2.2, 0.4),
            rr(8.0, 15.0, 2.4, 2.2, 0.4),
        ],
        LogoIcon::Camera => vec![
            Prim::Ring(Box::new(rr(4.2, 8.0, 15.6, 10.8, 2.2)), Box::new(Prim::Circle { cx: 12.0, cy: 13.4, r: 3.8 })),
            Prim::Circle { cx: 12.0, cy: 13.4, r: 2.2 },
            rr(8.8, 6.2, 6.4, 2.6, 0.9),
        ],
        LogoIcon::Cart => vec![
            Prim::Poly(vec![(3.8, 5.6), (7.4, 5.6), (8.4, 8.2), (20.0, 8.2), (17.8, 14.8), (9.6, 14.8), (6.4, 7.2), (3.8, 7.2)]),
            Prim::Circle { cx: 10.4, cy: 17.8, r: 1.6 },
            Prim::Circle { cx: 16.6, cy: 17.8, r: 1.6 },
        ],
        LogoIcon::Gift => vec![
            rr(5.6, 11.8, 5.7, 7.6, 0.8),
            rr(12.7, 11.8, 5.7, 7.6, 0.8),
            rr(4.6, 8.4, 6.7, 2.8, 0.8),
            rr(12.7, 8.4, 6.7, 2.8, 0.8),
            Prim::Ring(Box::new(Prim::Circle { cx: 9.8, cy: 6.4, r: 2.0 }), Box::new(Prim::Circle { cx: 9.8, cy: 6.4, r: 0.9 })),
            Prim::Ring(Box::new(Prim::Circle { cx: 14.2, cy: 6.4, r: 2.0 }), Box::new(Prim::Circle { cx: 14.2, cy: 6.4, r: 0.9 })),
        ],
        LogoIcon::Coffee => vec![
            Prim::RRect { x: 5.2, y: 9.2, w: 10.0, h: 9.4, r: [0.6, 0.6, 3.4, 3.4] },
            Prim::Ring(Box::new(Prim::Circle { cx: 16.0, cy: 12.8, r: 3.0 }), Box::new(Prim::Circle { cx: 16.0, cy: 12.8, r: 1.5 })),
            rr(7.4, 4.4, 1.3, 3.4, 0.65),
            rr(9.6, 3.8, 1.3, 4.0, 0.65),
            rr(11.8, 4.4, 1.3, 3.4, 0.65),
        ],
        // Tenedor y cuchillo.
        LogoIcon::Food => vec![
            rr(6.6, 4.4, 1.1, 5.6, 0.5),
            rr(8.3, 4.4, 1.1, 5.6, 0.5),
            rr(10.0, 4.4, 1.1, 5.6, 0.5),
            rr(6.6, 9.0, 4.5, 2.4, 1.1),
            rr(8.0, 10.0, 1.7, 9.6, 0.85),
            Prim::Poly(vec![(14.6, 4.4), (17.6, 6.0), (17.6, 12.6), (14.6, 12.6)]),
            rr(14.8, 12.0, 1.9, 7.6, 0.95),
        ],
        LogoIcon::Info => vec![Prim::Circle { cx: 12.0, cy: 7.4, r: 1.7 }, rr(10.7, 10.4, 2.6, 8.8, 1.3)],
        LogoIcon::Lock => vec![
            Prim::Ring(Box::new(rr(7.8, 4.2, 8.4, 10.4, 4.2)), Box::new(rr(9.6, 6.0, 4.8, 8.4, 2.4))),
            Prim::Ring(Box::new(rr(6.0, 10.6, 12.0, 9.0, 1.8)), Box::new(Prim::Circle { cx: 12.0, cy: 15.0, r: 1.5 })),
        ],
        LogoIcon::Check => vec![Prim::Poly(vec![(5.2, 12.6), (7.4, 10.4), (10.4, 13.4), (16.6, 7.2), (18.8, 9.4), (10.4, 17.8)])],
        LogoIcon::Bolt => vec![Prim::Poly(vec![(13.6, 3.6), (6.4, 13.4), (11.4, 13.4), (10.4, 20.4), (17.6, 10.4), (12.6, 10.4)])],
        LogoIcon::Bell => vec![
            Prim::RRect { x: 6.6, y: 6.6, w: 10.8, h: 9.8, r: [5.4, 5.4, 0.6, 0.6] },
            rr(4.8, 15.4, 14.4, 2.2, 1.1),
            Prim::Circle { cx: 12.0, cy: 19.0, r: 1.7 },
            Prim::Circle { cx: 12.0, cy: 5.4, r: 1.4 },
        ],
        LogoIcon::Bookmark => vec![Prim::Poly(vec![(7.0, 4.4), (17.0, 4.4), (17.0, 19.8), (12.0, 16.0), (7.0, 19.8)])],
        LogoIcon::Briefcase => vec![
            rr(4.2, 8.4, 15.6, 10.8, 1.8),
            Prim::Ring(Box::new(rr(8.6, 4.8, 6.8, 5.0, 1.4)), Box::new(rr(10.1, 6.3, 3.8, 3.6, 0.6))),
        ],
        LogoIcon::Book => vec![
            Prim::Poly(vec![(4.0, 6.2), (11.2, 5.4), (11.2, 19.0), (4.0, 19.6)]),
            Prim::Poly(vec![(12.8, 5.4), (20.0, 6.2), (20.0, 19.6), (12.8, 19.0)]),
        ],
        LogoIcon::Search => vec![
            Prim::Ring(Box::new(Prim::Circle { cx: 10.4, cy: 10.4, r: 5.8 }), Box::new(Prim::Circle { cx: 10.4, cy: 10.4, r: 3.8 })),
            Prim::Poly(vec![(14.0, 15.6), (15.6, 14.0), (20.0, 18.4), (18.4, 20.0)]),
        ],
        LogoIcon::Plane => vec![Prim::Poly(vec![
            (12.0, 3.6), (13.2, 5.0), (13.2, 9.6), (20.4, 13.6), (20.4, 15.4), (13.2, 13.4), (13.2, 17.2), (15.6, 18.8),
            (15.6, 20.4), (12.0, 19.4), (8.4, 20.4), (8.4, 18.8), (10.8, 17.2), (10.8, 13.4), (3.6, 15.4), (3.6, 13.6),
            (10.8, 9.6), (10.8, 5.0),
        ])],
        LogoIcon::Sun => {
            let mut v = vec![Prim::Circle { cx: 12.0, cy: 12.0, r: 4.2 }];
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let (c, s) = (a.cos(), a.sin());
                let (px, py) = (-s * 0.75, c * 0.75);
                let (r0, r1) = (6.0, 8.8);
                v.push(Prim::Poly(vec![
                    (12.0 + c * r0 + px, 12.0 + s * r0 + py),
                    (12.0 + c * r1 + px, 12.0 + s * r1 + py),
                    (12.0 + c * r1 - px, 12.0 + s * r1 - py),
                    (12.0 + c * r0 - px, 12.0 + s * r0 - py),
                ]));
            }
            v
        }
        LogoIcon::Moon => vec![Prim::Ring(
            Box::new(Prim::Circle { cx: 12.0, cy: 12.0, r: 7.4 }),
            Box::new(Prim::Circle { cx: 15.6, cy: 9.4, r: 6.2 }),
        )],
        LogoIcon::Leaf => {
            let mut v = Vec::new();
            for k in 0..=16 {
                v.push(quad((5.4, 18.6), (5.0, 5.0), (18.6, 5.4), k as f32 / 16.0));
            }
            for k in 1..16 {
                v.push(quad((18.6, 5.4), (19.0, 19.0), (5.4, 18.6), k as f32 / 16.0));
            }
            vec![Prim::Poly(v), Prim::Poly(vec![(4.2, 19.0), (5.2, 20.0), (8.0, 17.2), (7.0, 16.2)])]
        }
        LogoIcon::Paw => vec![
            Prim::Circle { cx: 12.0, cy: 15.4, r: 3.8 },
            Prim::Circle { cx: 7.2, cy: 10.6, r: 1.9 },
            Prim::Circle { cx: 10.2, cy: 7.0, r: 2.0 },
            Prim::Circle { cx: 13.8, cy: 7.0, r: 2.0 },
            Prim::Circle { cx: 16.8, cy: 10.6, r: 1.9 },
        ],
        LogoIcon::Tag => vec![Prim::Ring(
            Box::new(Prim::Poly(vec![(4.4, 4.4), (12.4, 4.4), (19.8, 11.8), (11.8, 19.8), (4.4, 12.4)])),
            Box::new(Prim::Circle { cx: 8.6, cy: 8.6, r: 1.6 }),
        )],
        LogoIcon::Percent => vec![
            Prim::Ring(Box::new(Prim::Circle { cx: 7.8, cy: 7.8, r: 2.9 }), Box::new(Prim::Circle { cx: 7.8, cy: 7.8, r: 1.4 })),
            Prim::Ring(Box::new(Prim::Circle { cx: 16.2, cy: 16.2, r: 2.9 }), Box::new(Prim::Circle { cx: 16.2, cy: 16.2, r: 1.4 })),
            Prim::Poly(vec![(16.4, 4.4), (18.6, 5.8), (7.6, 19.6), (5.4, 18.2)]),
        ],
    }
}

/// Forma del fondo de un icono listo.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconShape {
    Circle,
    Rounded,
    /// Sin fondo: solo el símbolo, del color elegido.
    None,
}

/// Recolorea una imagen con un solo color, conservando su forma. Si la imagen no tiene
/// transparencia (por ejemplo, un logo negro sobre fondo blanco), las zonas claras pasan a
/// ser transparentes y las oscuras toman el color.
pub fn tint_image(img: &RgbaImage, color: Rgba) -> RgbaImage {
    let total = (img.width() * img.height()).max(1) as usize;
    let opaque = img.pixels().filter(|p| p[3] > 250).count() * 100 / total >= 95;
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let a = p[3] as f32 / 255.0;
        let a = if opaque {
            let l = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
            a * (1.0 - l).clamp(0.0, 1.0)
        } else {
            a
        };
        *p = image::Rgba([color[0], color[1], color[2], (a * color[3] as f32).round() as u8]);
    }
    out
}

/// Busca un código QR en una imagen y devuelve su contenido (prueba también con la imagen
/// más pequeña, que en fotos grandes ayuda al detector).
pub fn decode_qr(img: &RgbaImage) -> Option<String> {
    let try_one = |im: &RgbaImage| -> Option<String> {
        let (w, h) = (im.width() as usize, im.height() as usize);
        let gray: Vec<u8> = im
            .pixels()
            .map(|p| {
                let a = p[3] as f32 / 255.0;
                let l = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                (l * a + 255.0 * (1.0 - a)) as u8
            })
            .collect();
        for invert in [false, true] {
            let mut prep = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
                let v = gray[y * w + x];
                if invert { 255 - v } else { v }
            });
            for g in prep.detect_grids() {
                if let Ok((_, content)) = g.decode() {
                    return Some(content);
                }
            }
        }
        None
    };
    if let Some(c) = try_one(img) {
        return Some(c);
    }
    for side in [1200u32, 800, 500] {
        if img.width().max(img.height()) > side {
            let k = side as f32 / img.width().max(img.height()) as f32;
            let small = image::imageops::resize(
                img,
                ((img.width() as f32 * k) as u32).max(1),
                ((img.height() as f32 * k) as u32).max(1),
                image::imageops::FilterType::Triangle,
            );
            if let Some(c) = try_one(&small) {
                return Some(c);
            }
        }
    }
    None
}

/// Un icono listo para el centro (512 px): el símbolo del color `fg` sobre un fondo del
/// color `bg` con la forma `shape`.
pub fn builtin_logo(icon: LogoIcon, bg: Rgba, fg: Rgba, shape: IconShape) -> RgbaImage {
    let w = 24.0;
    let mut layers = Vec::new();
    match shape {
        IconShape::Circle => layers.push(Layer { prims: vec![Prim::Circle { cx: 12.0, cy: 12.0, r: 12.0 }], fill: Fill::solid(bg), gbox: (0.0, 0.0, w, w) }),
        IconShape::Rounded => layers.push(Layer { prims: vec![rr(0.0, 0.0, w, w, 5.5)], fill: Fill::solid(bg), gbox: (0.0, 0.0, w, w) }),
        IconShape::None => {}
    }
    layers.push(Layer { prims: icon_glyph(icon), fill: Fill::solid(fg), gbox: (0.0, 0.0, w, w) });
    let scene = Scene {
        w,
        h: w,
        layers,
        logo_box: None,
        logo_round: false,
        text: None,
        qr_origin: (0.0, 0.0),
        qr_size: 1,
    };
    let font = ab_glyph::FontArc::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).expect("fuente interna");
    rasterize(&scene, None, &font, 512)
}

/// Icono blanco (sin círculo) para los botones de la interfaz.
pub fn logo_icon_preview(icon: LogoIcon, font: &ab_glyph::FontArc, px: u32) -> RgbaImage {
    icon_from(icon_glyph(icon), 24.0, font, px)
}

/// Un logo de ejemplo (estrella blanca sobre un círculo con degradado) para probar la función.
pub fn sample_logo() -> RgbaImage {
    let n = 256u32;
    let k = n as f32;
    let circle = Prim::Circle { cx: 0.5, cy: 0.5, r: 0.5 };
    let st = star(0.5, 0.53, 0.36, 0.15);
    let mut img = RgbaImage::new(n, n);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (u, v) = ((x as f32 + 0.5) / k, (y as f32 + 0.5) / k);
        let ca = (0.5 - circle.sd(u, v) * k).clamp(0.0, 1.0);
        let sa = (0.5 - st.sd(u, v) * k).clamp(0.0, 1.0);
        let t = (u + v) * 0.5;
        let c = lerp_color([255, 140, 40, 255], [230, 40, 120, 255], t);
        let r = c[0] * (1.0 - sa) + sa;
        let g = c[1] * (1.0 - sa) + sa;
        let b = c[2] * (1.0 - sa) + sa;
        *p = image::Rgba([(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, (ca * 255.0) as u8]);
    }
    img
}

/// Cómo se comprobó que el QR se puede leer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadKind {
    /// Encontrado y leído en la imagen completa, como una cámara.
    Camera,
    /// Los módulos se distinguen bien y la corrección de errores recupera el contenido.
    Modules,
}

/// Por qué no se pudo leer el QR dibujado.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadError {
    LowContrast,
    Mismatch,
    Unreadable,
}

impl ReadError {
    /// Explicación para la persona, en el idioma elegido.
    pub fn message(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            ReadError::LowContrast => tr("Contraste insuficiente entre el código y el fondo."),
            ReadError::Mismatch => tr("Se lee, pero el contenido no coincide."),
            ReadError::Unreadable => tr("No se pudo leer. Prueba más contraste, un logo más pequeño o más corrección."),
        }
    }
}

/// Intenta leer el QR dibujado, como haría un teléfono.
pub fn verify(img: &RgbaImage, scene: &Scene, expected: &str) -> Result<ReadKind, ReadError> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let gray: Vec<f32> = img
        .pixels()
        .map(|p| {
            let a = p[3] as f32 / 255.0;
            let l = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
            l * a + 255.0 * (1.0 - a)
        })
        .collect();
    let mut wrong = false;
    for invert in [false, true] {
        let mut prep = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
            let v = gray[y * w + x] as u8;
            if invert { 255 - v } else { v }
        });
        for g in prep.detect_grids() {
            if let Ok((_, content)) = g.decode() {
                if content == expected {
                    return Ok(ReadKind::Camera);
                }
                wrong = true;
            }
        }
    }
    // Segunda prueba: mirar el centro de cada módulo. Los ojos decorados confunden al detector
    // sencillo que usamos, pero no a las cámaras de los móviles actuales.
    let n = scene.qr_size.max(1) as usize;
    let scale = w as f32 / scene.w;
    let (ox, oy) = scene.qr_origin;
    let r = (scale * 0.12) as i64;
    let mut samples = vec![0.0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let cx = ((ox + x as f32 + 0.5) * scale) as i64;
            let cy = ((oy + y as f32 + 0.5) * scale) as i64;
            let (mut sum, mut cnt) = (0.0, 0.0);
            for yy in cy - r..=cy + r {
                for xx in cx - r..=cx + r {
                    if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h {
                        sum += gray[yy as usize * w + xx as usize];
                        cnt += 1.0;
                    }
                }
            }
            samples[y * n + x] = if cnt > 0.0 { sum / cnt } else { 255.0 };
        }
    }
    // Umbral por dos grupos (oscuros y claros), sin usar el resultado esperado.
    let mut lo = samples.iter().cloned().fold(f32::MAX, f32::min);
    let mut hi = samples.iter().cloned().fold(f32::MIN, f32::max);
    for _ in 0..12 {
        let t = (lo + hi) * 0.5;
        let (mut a, mut na, mut b, mut nb) = (0.0, 0.0, 0.0, 0.0);
        for &v in &samples {
            if v < t {
                a += v;
                na += 1.0;
            } else {
                b += v;
                nb += 1.0;
            }
        }
        if na > 0.0 {
            lo = a / na;
        }
        if nb > 0.0 {
            hi = b / nb;
        }
    }
    if hi - lo < 40.0 {
        return Err(ReadError::LowContrast);
    }
    let t = (lo + hi) * 0.5;
    // El centro de un ojo siempre es un módulo "oscuro" del código (las esquinas pueden ir redondeadas).
    // Se vota con el centro y los lados del marco de los tres ojos.
    let mut votes = 0i32;
    for (ex, ey) in [(0usize, 0usize), (n - 7, 0), (0, n - 7)] {
        for (dx, dy) in [(3usize, 3usize), (3, 0), (0, 3), (6, 3), (3, 6)] {
            votes += if samples[(ey + dy) * n + ex + dx] < t { 1 } else { -1 };
        }
    }
    let dark_is_low = votes >= 0;
    let grid = rqrr::SimpleGrid::from_func(n, |x, y| (samples[y * n + x] < t) == dark_is_low);
    if let Ok((_, content)) = rqrr::Grid::new(grid).decode() {
        if content == expected {
            return Ok(ReadKind::Modules);
        }
        wrong = true;
    }
    if wrong {
        return Err(ReadError::Mismatch);
    }
    Err(ReadError::Unreadable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_readable() {
        let font = ab_glyph::FontArc::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).unwrap();
        let text = "https://www.ejemplo.com";
        let rules = Rules { ecc: Ecc::Q, ..Rules::default() };
        let q = crate::qr::encode(text, &rules).unwrap();
        let _ = std::fs::create_dir_all("shots");
        for m in ModuleShape::ALL {
            let style = Style { module_shape: m, ..Style::default() };
            let scene = build_scene(&q, &style, &rules, false);
            let img = rasterize(&scene, None, &font, 720);
            let r = verify(&img, &scene, text);
            println!("{:?}: {:?}", m, r);
            assert!(r.is_ok(), "{:?} no se lee", m);
        }
        // Cada marco y centro de ojo, y cada tipo de marco con texto.
        for e in EyeFrame::ALL {
            let style = Style { eye_frame: e, ..Style::default() };
            let scene = build_scene(&q, &style, &rules, false);
            let img = rasterize(&scene, None, &font, 720);
            assert!(verify(&img, &scene, text).is_ok(), "{:?} no se lee", e);
        }
        for b in EyeBall::ALL {
            let style = Style { eye_ball: b, ..Style::default() };
            let scene = build_scene(&q, &style, &rules, false);
            let img = rasterize(&scene, None, &font, 720);
            assert!(verify(&img, &scene, text).is_ok(), "{:?} no se lee", b);
        }
        for f in FrameStyle::ALL {
            let style = Style { frame: f, frame_color: [20, 20, 60, 255], ..Style::default() };
            let scene = build_scene(&q, &style, &rules, false);
            let img = rasterize(&scene, None, &font, 720);
            assert!(verify(&img, &scene, text).is_ok(), "{:?} no se lee", f);
            img.save(format!("shots/frame_{:?}.png", f)).unwrap();
        }
        // Los iconos listos, recortados en círculo, también dejan leer el código.
        let hrules = Rules { ecc: Ecc::H, ..Rules::default() };
        let hq = crate::qr::encode(text, &hrules).unwrap();
        for icon in LogoIcon::ALL {
            let logo = builtin_logo(icon, [99, 91, 255, 255], [255, 255, 255, 255], IconShape::Circle);
            let style = Style { logo_round: true, ..Style::default() };
            let scene = build_scene(&hq, &style, &hrules, true);
            let img = rasterize(&scene, Some(&logo), &font, 720);
            assert!(verify(&img, &scene, text).is_ok(), "{:?} no se lee", icon);
            img.save(format!("shots/icon_{:?}.png", icon)).unwrap();
        }
        // Diseños al azar.
        let mut fails = 0;
        for seed in 0..40u64 {
            let style = random_style(seed);
            let scene = build_scene(&q, &style, &rules, false);
            let img = rasterize(&scene, None, &font, 480);
            if verify(&img, &scene, text).is_err() {
                fails += 1;
            }
        }
        println!("al azar ilegibles: {fails}/40");
        let logo = sample_logo();
        let hq = crate::qr::encode(text, &hrules).unwrap();
        for (i, p) in PRESETS.iter().enumerate() {
            let style = (p.style)();
            let scene = build_scene(&q, &style, &rules, false);
            let img = rasterize(&scene, None, &font, 720);
            let r = verify(&img, &scene, text);
            println!("preset {}: {:?}", p.name, r);
            img.save(format!("shots/plain_{i}.png")).unwrap();
            assert!(r.is_ok(), "{} no se lee", p.name);
            let scene = build_scene(&hq, &style, &hrules, true);
            let img = rasterize(&scene, Some(&logo), &font, 720);
            let r = verify(&img, &scene, text);
            println!("preset {} + logo: {:?}", p.name, r);
            assert!(r.is_ok(), "{} con logo no se lee", p.name);
            img.save(format!("shots/preset_{i}.png")).unwrap();
            let svg = to_svg(&scene, Some(&logo), 512);
            assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
        }
    }

    /// Un QR dibujado por la app se puede volver a leer desde la imagen, también con un
    /// icono de cualquier forma, y el recoloreado conserva la forma del logo.
    #[test]
    fn read_back_and_tint() {
        let font = ab_glyph::FontArc::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).unwrap();
        let text = "https://github.com/TheXian10/SuperQR";
        let rules = Rules { ecc: Ecc::H, ..Rules::default() };
        let q = crate::qr::encode(text, &rules).unwrap();
        for (i, shape) in [IconShape::Circle, IconShape::Rounded, IconShape::None].into_iter().enumerate() {
            let logo = builtin_logo(LogoIcon::ALL[i * 7], [200, 40, 90, 255], [255, 255, 255, 255], shape);
            let scene = build_scene(&q, &Style::default(), &rules, true);
            let img = rasterize(&scene, Some(&logo), &font, 800);
            assert_eq!(decode_qr(&img).as_deref(), Some(text), "forma {:?}", shape);
        }
        // Una imagen opaca (negro sobre blanco) se vuelve de un color con fondo transparente.
        let mut img = RgbaImage::from_pixel(10, 10, image::Rgba([255, 255, 255, 255]));
        img.put_pixel(5, 5, image::Rgba([0, 0, 0, 255]));
        let t = tint_image(&img, [10, 120, 200, 255]);
        assert_eq!(t.get_pixel(0, 0)[3], 0);
        assert_eq!(*t.get_pixel(5, 5), image::Rgba([10, 120, 200, 255]));
    }

    /// Mide cuánto tarda dibujar (se ejecuta a mano: `cargo test --release bench -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn bench_render() {
        let font = ab_glyph::FontArc::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).unwrap();
        let text = "https://www.ejemplo.com/una/direccion/bastante/larga?con=parametros&y=mas&datos=para&que=salga&un=codigo&grande=1234567890";
        let rules = Rules { ecc: Ecc::H, ..Rules::default() };
        let q = crate::qr::encode(text, &rules).unwrap();
        println!("versión {} ({}×{})", q.version, q.size, q.size);
        for (name, style) in [("clásico", Style::default()), ("océano", (PRESETS[1].style)()), ("fiesta", (PRESETS[14].style)())] {
            let scene = build_scene(&q, &style, &rules, false);
            for px in [720u32, 2048, 4096] {
                let t = std::time::Instant::now();
                let img = rasterize(&scene, None, &font, px);
                println!("{name:8} {px:5} px: {:6.1} ms", t.elapsed().as_secs_f64() * 1000.0);
                if px == 720 {
                    let t = std::time::Instant::now();
                    let _ = verify(&img, &scene, text);
                    println!("{name:8} verificar: {:6.1} ms", t.elapsed().as_secs_f64() * 1000.0);
                }
            }
        }
        let t = std::time::Instant::now();
        for p in PRESETS {
            let scene = build_scene(&q, &(p.style)(), &rules, false);
            let _ = rasterize(&scene, None, &font, 240);
        }
        println!("31 miniaturas: {:6.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    }
}
