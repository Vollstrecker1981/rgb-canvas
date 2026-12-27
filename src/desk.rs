//! Zeichnet den Schreibtisch: erkennbare Geräte und das Licht ihrer LEDs.

use rgb_canvas::backend::Kind;
use rgb_canvas::effects::Rgb;
use rgb_canvas::engine::Scene;
use tiny_skia::{
    Color, FillRule, GradientStop, Paint, PathBuilder, Pixmap, Point, RadialGradient, Rect,
    SpreadMode, Stroke, Transform,
};

const DESK: [u8; 3] = [16, 16, 16];
const GLOW_SCALE: u32 = 4;

fn solid(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(r, g, b, a);
    paint
}

/// Rechteck mit runden Ecken um den Mittelpunkt (cx, cy).
fn rounded(cx: f32, cy: f32, w: f32, h: f32, radius: f32) -> Option<tiny_skia::Path> {
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let (l, t, right, bottom) = (cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0);
    let mut p = PathBuilder::new();
    p.move_to(l + r, t);
    p.line_to(right - r, t);
    p.quad_to(right, t, right, t + r);
    p.line_to(right, bottom - r);
    p.quad_to(right, bottom, right - r, bottom);
    p.line_to(l + r, bottom);
    p.quad_to(l, bottom, l, bottom - r);
    p.line_to(l, t + r);
    p.quad_to(l, t, l + r, t);
    p.close();
    p.finish()
}

struct Canvas {
    pixmap: Pixmap,
}

impl Canvas {
    fn fill(&mut self, path: Option<tiny_skia::Path>, paint: &Paint, at: Transform) {
        if let Some(path) = path {
            self.pixmap
                .fill_path(&path, paint, FillRule::Winding, at, None);
        }
    }

    fn outline(&mut self, path: Option<tiny_skia::Path>, paint: &Paint, width: f32, at: Transform) {
        if let Some(path) = path {
            let stroke = Stroke {
                width,
                ..Stroke::default()
            };
            self.pixmap.stroke_path(&path, paint, &stroke, at, None);
        }
    }

    /// Weicher Lichtschein einer LED auf dem Tisch.
    fn glow(&mut self, x: f32, y: f32, radius: f32, Rgb(r, g, b): Rgb) {
        if r.max(g).max(b) < 8 {
            return;
        }
        let center = Point::from_xy(x, y);
        let shader = RadialGradient::new(
            center,
            0.0,
            center,
            radius,
            vec![
                GradientStop::new(0.0, Color::from_rgba8(r, g, b, 70)),
                GradientStop::new(1.0, Color::from_rgba8(r, g, b, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        );
        let rect = Rect::from_xywh(x - radius, y - radius, radius * 2.0, radius * 2.0);
        if let (Some(shader), Some(rect)) = (shader, rect) {
            let paint = Paint {
                shader,
                ..Paint::default()
            };
            self.pixmap
                .fill_rect(rect, &paint, Transform::identity(), None);
        }
    }

    /// Gehäuse eines Geräts, um den Ursprung gezeichnet.
    fn body(&mut self, kind: Kind, w: f32, h: f32, unit: f32, at: Transform) {
        let shell = solid(34, 34, 34, 255);
        let edge = solid(72, 72, 72, 255);
        let detail = solid(56, 56, 56, 255);
        let shape = |c: &mut Canvas, path: Option<tiny_skia::Path>| {
            c.fill(path.clone(), &shell, at);
            c.outline(path, &edge, unit, at);
        };
        match kind {
            Kind::Keyboard => shape(self, rounded(0.0, 0.0, w * 1.04, h * 1.1, 10.0 * unit)),
            Kind::Mouse => {
                shape(self, rounded(0.0, 0.0, w, h, w / 2.0));
                self.fill(rounded(0.0, -h * 0.33, unit, h * 0.3, 0.0), &detail, at);
                self.fill(
                    rounded(0.0, -h * 0.3, w * 0.12, h * 0.13, w * 0.06),
                    &edge,
                    at,
                );
            }
            Kind::Fan => {
                let r = w.min(h) / 2.0;
                shape(self, rounded(0.0, 0.0, w, h, 12.0 * unit));
                self.outline(
                    PathBuilder::from_circle(0.0, 0.0, r * 0.92),
                    &edge,
                    unit,
                    at,
                );
                for i in 0..7 {
                    let turn = at.pre_rotate(i as f32 * 360.0 / 7.0);
                    let mut p = PathBuilder::new();
                    p.move_to(r * 0.2, -r * 0.05);
                    p.quad_to(r * 0.45, -r * 0.4, r * 0.68, -r * 0.2);
                    p.quad_to(r * 0.5, r * 0.02, r * 0.2, r * 0.1);
                    p.close();
                    self.fill(p.finish(), &detail, turn);
                }
                self.fill(PathBuilder::from_circle(0.0, 0.0, r * 0.2), &edge, at);
            }
            Kind::Ram => {
                for side in [-0.25, 0.25] {
                    let x = side * w;
                    shape(self, rounded(x, 0.0, w * 0.36, h, 3.0 * unit));
                    // Kontaktleiste am unteren Ende.
                    self.fill(
                        rounded(x, h * 0.52, w * 0.28, h * 0.03, 0.0),
                        &solid(150, 125, 60, 255),
                        at,
                    );
                }
            }
            Kind::Strip => shape(self, rounded(0.0, 0.0, w * 1.02, h * 0.62, h * 0.2)),
            Kind::Other => shape(self, rounded(0.0, 0.0, w, h, 8.0 * unit)),
        }
    }
}

/// Bild um den Faktor `GLOW_SCALE` weich vergrößern. Eigene Ganzzahl-Rechnung,
/// weil das hier in jedem Bild über die ganze Fläche läuft.
fn enlarge(small: &Pixmap, big: &mut Pixmap) {
    let (sw, sh) = (small.width() as usize, small.height() as usize);
    let (bw, scale) = (big.width() as usize, GLOW_SCALE as usize);
    // Für eine Zielkoordinate: die beiden Quellpunkte und das Gewicht in 1/256.
    let sample = |i: usize, len: usize| {
        let p = ((i * 256 + 128) / scale).saturating_sub(128);
        let first = (p / 256).min(len - 1);
        (first, (first + 1).min(len - 1), (p % 256) as u32)
    };
    let columns: Vec<_> = (0..bw).map(|x| sample(x, sw)).collect();
    let source = small.data();
    for (y, row) in big.data_mut().chunks_exact_mut(bw * 4).enumerate() {
        let (top, bottom, fy) = sample(y, sh);
        for (pixel, &(left, right, fx)) in row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
            for (channel, value) in pixel.iter_mut().enumerate() {
                let at = |x: usize, y: usize| source[(y * sw + x) * 4 + channel] as u32;
                let upper = at(left, top) * (256 - fx) + at(right, top) * fx;
                let lower = at(left, bottom) * (256 - fx) + at(right, bottom) * fx;
                *value = ((upper * (256 - fy) + lower * fy) >> 16) as u8;
            }
        }
    }
}

/// Größe und Form einer einzelnen LED im Gerät: (Breite, Höhe, Eckenradius).
fn led_size(kind: Kind, w: f32, h: f32, leds: usize, unit: f32) -> (f32, f32, f32) {
    match kind {
        Kind::Keyboard => {
            // Tastenraster aus Seitenverhältnis und LED-Zahl schätzen.
            let cell = (w * h / leds.max(1) as f32).sqrt();
            (cell * 0.72, cell * 0.72, 3.0 * unit)
        }
        Kind::Ram => (w * 0.24, h / 12.0, 2.0 * unit),
        Kind::Strip => (h * 0.3, h * 0.3, unit),
        Kind::Mouse | Kind::Fan | Kind::Other => {
            let d = (w.min(h) * 0.09).max(5.0 * unit);
            (d, d, d / 2.0)
        }
    }
}

/// Das Bild in `width` Pixeln Breite; die Höhe folgt aus dem Seitenverhältnis.
pub fn render(scene: &Scene, width: u32, selected: Option<usize>) -> Option<Pixmap> {
    let height = (width as f32 / rgb_canvas::layout::ASPECT).round() as u32;
    let mut canvas = Canvas {
        pixmap: Pixmap::new(width, height)?,
    };
    let (cw, ch) = (width as f32, height as f32);
    let unit = cw / 1000.0;

    // Der Schein ist weich, deshalb reicht ein Viertel der Auflösung.
    let mut light = Canvas {
        pixmap: Pixmap::new(width.div_ceil(GLOW_SCALE), height.div_ceil(GLOW_SCALE))?,
    };
    light
        .pixmap
        .fill(Color::from_rgba8(DESK[0], DESK[1], DESK[2], 255));

    // Erst alles Licht, dann die Gehäuse, damit kein Schein ein Gerät überdeckt.
    for (i, device) in scene.devices.iter().enumerate() {
        let spread = if device.info.kind == Kind::Keyboard {
            34.0
        } else {
            42.0
        };
        for ((x, y), &color) in scene.led_positions(i).zip(&scene.frame[i]) {
            let shrink = GLOW_SCALE as f32;
            light.glow(
                x * cw / shrink,
                y * ch / shrink,
                spread * unit / shrink,
                color,
            );
        }
    }

    enlarge(&light.pixmap, &mut canvas.pixmap);

    for (i, device) in scene.devices.iter().enumerate() {
        let p = device.placement;
        let (w, h) = (p.width * cw, p.height * ch);
        let at = Transform::from_translate(p.x * cw, p.y * ch).pre_rotate(p.rotation);
        canvas.body(device.info.kind, w, h, unit, at);

        let (lw, lh, radius) = led_size(device.info.kind, w, h, scene.led_count(i), unit);
        for ((x, y), &Rgb(r, g, b)) in scene.led_positions(i).zip(&scene.frame[i]) {
            let led = Transform::from_translate(x * cw, y * ch).pre_rotate(p.rotation);
            // Unbeleuchtete LEDs bleiben als dunkle Fläche sichtbar.
            let paint = solid(r.max(44), g.max(44), b.max(44), 255);
            canvas.fill(rounded(0.0, 0.0, lw, lh, radius), &paint, led);
        }

        if selected == Some(i) {
            let pad = 18.0 * unit;
            canvas.outline(
                rounded(0.0, 0.0, w + pad, h + pad, 14.0 * unit),
                &solid(242, 242, 242, 255),
                1.5 * unit,
                at,
            );
        }
    }
    Some(canvas.pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgb_canvas::backend::{Backend, FakeBackend};

    #[test]
    fn leds_light_up_the_desk() {
        let mut scene = Scene::new(FakeBackend.devices());
        let lit = render(&scene, 800, Some(0)).unwrap();
        assert_eq!((lit.width(), lit.height()), (800, 400));
        scene.power = false;
        scene.advance(0.0);
        let dark = render(&scene, 800, None).unwrap();
        assert_ne!(lit.data(), dark.data());
    }
}
#[cfg(test)]
mod timing {
    use super::*;
    use rgb_canvas::backend::{Backend, FakeBackend};

    #[test]
    #[ignore = "Messung, keine Prüfung"]
    fn frame_time() {
        let scene = Scene::new(FakeBackend.devices());
        let start = std::time::Instant::now();
        for _ in 0..100 {
            render(&scene, 1600, None).unwrap();
        }
        println!("{:?} je Bild", start.elapsed() / 100);
    }
}
