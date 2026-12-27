//! Raum und Geräte in 3D. Maße in Metern: x nach rechts, y nach oben,
//! z zum Betrachter; der Ursprung liegt in der Mitte des Fußbodens.

pub type Vec3 = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

impl Default for Room {
    fn default() -> Self {
        Room {
            width: 5.0,
            height: 2.5,
            depth: 4.0,
        }
    }
}

impl Room {
    /// Punkt als Anteile des Raums (0..1): links→rechts, unten→oben, hinten→vorne.
    pub fn normalize(&self, [x, y, z]: Vec3) -> Vec3 {
        [x / self.width + 0.5, y / self.height, z / self.depth + 0.5]
    }
}

/// Art des Geräts; bestimmt Größe, LED-Anordnung und Darstellung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyboard,
    Mouse,
    Fan,
    Ram,
    Strip,
    Bulb,
    MoodLamp,
    Ceiling,
}

impl Kind {
    /// Abmessungen (Breite, Höhe, Tiefe) bei Größenfaktor 1.
    pub fn size(self) -> Vec3 {
        match self {
            Kind::Keyboard => [0.44, 0.03, 0.15],
            Kind::Mouse => [0.07, 0.04, 0.12],
            Kind::Fan => [0.14, 0.14, 0.025],
            Kind::Ram => [0.07, 0.13, 0.008],
            Kind::Strip => [0.9, 0.02, 0.02],
            Kind::Bulb => [0.11, 0.15, 0.11],
            Kind::MoodLamp => [0.1, 0.24, 0.1],
            Kind::Ceiling => [0.45, 0.07, 0.45],
        }
    }

    /// LED-Positionen relativ zur Gerätemitte, bei Größenfaktor 1.
    pub fn led_positions(self, leds: usize) -> Vec<Vec3> {
        let [w, h, d] = self.size();
        // Mitte des i-ten von n gleich großen Abschnitten, -0.5..0.5.
        let step = |i: usize, n: usize| (i as f32 + 0.5) / n as f32 - 0.5;
        let circle = |i: usize| {
            let a = i as f32 / leds as f32 * std::f32::consts::TAU;
            (a.cos(), a.sin())
        };
        match self {
            Kind::Keyboard => {
                let rows = 6.min(leds.max(1));
                let columns = leds.div_ceil(rows);
                (0..leds)
                    .map(|i| {
                        let x = step(i % columns, columns) * w * 0.94;
                        [x, h / 2.0, step(i / columns, rows) * d * 0.88]
                    })
                    .collect()
            }
            Kind::Mouse | Kind::Ceiling => (0..leds)
                .map(|i| {
                    let (c, s) = circle(i);
                    let y = if self == Kind::Mouse {
                        h / 2.0
                    } else {
                        -h / 2.0
                    };
                    [c * w * 0.38, y, s * d * 0.38]
                })
                .collect(),
            Kind::Fan => (0..leds)
                .map(|i| {
                    let (c, s) = circle(i);
                    [c * w * 0.42, s * h * 0.42, d / 2.0]
                })
                .collect(),
            Kind::Ram => {
                let per_stick = leds.div_ceil(2).max(1);
                (0..leds)
                    .map(|i| {
                        let x = if i % 2 == 0 { -0.25 } else { 0.25 } * w;
                        [x, step(i / 2, per_stick) * h, d / 2.0]
                    })
                    .collect()
            }
            Kind::Strip => (0..leds)
                .map(|i| [step(i, leds) * w, h / 2.0, 0.0])
                .collect(),
            Kind::Bulb | Kind::MoodLamp => (0..leds)
                .map(|i| [0.0, step(i, leds) * h * 0.6 + h * 0.1, 0.0])
                .collect(),
        }
    }
}

/// Lage eines Geräts: Mittelpunkt, Drehung um die Hochachse in Grad und Größe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub position: Vec3,
    pub yaw: f32,
    pub scale: f32,
}

impl Placement {
    pub fn new(position: Vec3, yaw: f32) -> Self {
        Placement {
            position,
            yaw,
            scale: 1.0,
        }
    }

    /// Punkt im Gerät auf den Raum abbilden.
    pub fn map(&self, local: Vec3) -> Vec3 {
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        let [x, y, z] = local.map(|v| v * self.scale);
        let [px, py, pz] = self.position;
        [px + x * cos + z * sin, py + y, pz - x * sin + z * cos]
    }

    /// Verschieben; der Mittelpunkt bleibt im Raum.
    pub fn move_by(&mut self, delta: Vec3, room: &Room) {
        let [x, y, z] = &mut self.position;
        *x = (*x + delta[0]).clamp(-room.width / 2.0, room.width / 2.0);
        *y = (*y + delta[1]).clamp(0.0, room.height);
        *z = (*z + delta[2]).clamp(-room.depth / 2.0, room.depth / 2.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
    }

    #[test]
    fn every_kind_has_the_requested_leds() {
        for kind in [Kind::Keyboard, Kind::Ram, Kind::Bulb, Kind::Ceiling] {
            for leds in [1, 7, 16, 108] {
                assert_eq!(kind.led_positions(leds).len(), leds);
            }
        }
    }

    #[test]
    fn map_scales_and_turns_around_the_vertical_axis() {
        let mut p = Placement::new([1.0, 1.0, 0.0], 90.0);
        p.scale = 2.0;
        assert!(close(p.map([0.5, 0.1, 0.0]), [1.0, 1.2, -1.0]));
    }

    #[test]
    fn moving_stays_in_the_room() {
        let mut p = Placement::new([0.0, 1.0, 0.0], 0.0);
        p.move_by([99.0, -99.0, -99.0], &Room::default());
        assert_eq!(p.position, [2.5, 0.0, -2.0]);
    }
}
