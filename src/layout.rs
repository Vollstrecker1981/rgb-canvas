//! Anordnung der Geräte auf der Fläche. Alle Maße sind Anteile der Fläche (0..1).

/// Seitenverhältnis der Fläche (Breite / Höhe).
pub const ASPECT: f32 = 1.6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Strip { leds: usize },
    Matrix { columns: usize, rows: usize },
    Ring { leds: usize },
}

impl Shape {
    /// LED-Positionen innerhalb des Geräterechtecks, jeweils 0..1.
    pub fn local_positions(self) -> Vec<(f32, f32)> {
        let step = |i: usize, n: usize| (i as f32 + 0.5) / n as f32;
        match self {
            Shape::Strip { leds } => (0..leds).map(|i| (step(i, leds), 0.5)).collect(),
            Shape::Matrix { columns, rows } => (0..rows)
                .flat_map(|r| (0..columns).map(move |c| (step(c, columns), step(r, rows))))
                .collect(),
            Shape::Ring { leds } => (0..leds)
                .map(|i| {
                    let a = i as f32 / leds as f32 * std::f32::consts::TAU;
                    (0.5 + 0.42 * a.cos(), 0.5 + 0.42 * a.sin())
                })
                .collect(),
        }
    }
}

/// Lage eines Geräts: Mittelpunkt, Größe und Drehung in Grad.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub rotation: f32,
}

impl Placement {
    /// Punkt im Geräterechteck (0..1) auf die Fläche abbilden.
    pub fn map(&self, (u, v): (f32, f32)) -> (f32, f32) {
        // In Höheneinheiten drehen, damit die Drehung nicht verzerrt.
        let dx = (u - 0.5) * self.width * ASPECT;
        let dy = (v - 0.5) * self.height;
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        (
            self.x + (dx * cos - dy * sin) / ASPECT,
            self.y + dx * sin + dy * cos,
        )
    }

    /// Umschließendes, nicht gedrehtes Rechteck: (links, oben, Breite, Höhe).
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|c| self.map(c));
        let min = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MAX, f32::min);
        let max = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::MIN, f32::max);
        let (left, top) = (min(|p| p.0), min(|p| p.1));
        (left, top, max(|p| p.0) - left, max(|p| p.1) - top)
    }

    /// Verschieben, der Mittelpunkt bleibt auf der Fläche.
    pub fn move_by(&mut self, dx: f32, dy: f32) {
        self.x = (self.x + dx).clamp(0.0, 1.0);
        self.y = (self.y + dy).clamp(0.0, 1.0);
    }
}

/// Sinnvolle Startanordnung für die simulierten Geräte, sonst ein Raster.
pub fn default_placement(index: usize) -> Placement {
    const PRESET: [(f32, f32, f32, f32); 5] = [
        (0.40, 0.70, 0.52, 0.28),
        (0.82, 0.70, 0.10, 0.20),
        (0.18, 0.27, 0.18, 0.29),
        (0.44, 0.25, 0.08, 0.34),
        (0.75, 0.22, 0.36, 0.07),
    ];
    let (x, y, width, height) = PRESET.get(index).copied().unwrap_or_else(|| {
        let i = index - PRESET.len();
        (
            0.12 + (i % 4) as f32 * 0.25,
            0.2 + ((i / 4) % 3) as f32 * 0.3,
            0.2,
            0.2,
        )
    });
    Placement {
        x,
        y,
        width,
        height,
        rotation: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5
    }

    #[test]
    fn matrix_is_row_major() {
        let p = Shape::Matrix {
            columns: 2,
            rows: 2,
        }
        .local_positions();
        assert_eq!(p, [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)]);
    }

    #[test]
    fn map_centers_and_rotates() {
        let mut p = Placement {
            x: 0.5,
            y: 0.5,
            width: 0.25,
            height: 0.1,
            rotation: 0.0,
        };
        assert!(close(p.map((1.0, 0.5)), (0.625, 0.5)));
        p.rotation = 90.0;
        assert!(close(p.map((1.0, 0.5)), (0.5, 0.5 + 0.25 * ASPECT / 2.0)));
    }

    #[test]
    fn moving_stays_on_canvas() {
        let mut p = default_placement(0);
        p.move_by(5.0, -5.0);
        assert_eq!((p.x, p.y), (1.0, 0.0));
    }
}
