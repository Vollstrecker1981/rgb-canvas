//! Raum und Geräte in 3D. Maße in Metern: x nach rechts, y nach oben,
//! z zum Betrachter; der Ursprung liegt in der Mitte des Fußbodens.

use serde::{Deserialize, Serialize};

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Reihenfolge in der Leiste zum Hinzufügen.
    pub const ALL: [Kind; 8] = [
        Kind::Bulb,
        Kind::MoodLamp,
        Kind::Ceiling,
        Kind::Strip,
        Kind::Keyboard,
        Kind::Mouse,
        Kind::Fan,
        Kind::Ram,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Keyboard => "Tastatur",
            Kind::Mouse => "Maus",
            Kind::Fan => "Lüfter",
            Kind::Ram => "RAM",
            Kind::Strip => "LED-Streifen",
            Kind::Bulb => "Lampe",
            Kind::MoodLamp => "Stimmungslicht",
            Kind::Ceiling => "Deckenlicht",
        }
    }

    /// Anzahl LEDs eines neu hinzugefügten Geräts.
    pub fn default_leds(self) -> usize {
        match self {
            Kind::Keyboard => 108,
            Kind::Mouse => 8,
            Kind::Fan | Kind::Ram => 16,
            Kind::Strip => 30,
            Kind::Bulb | Kind::MoodLamp => 1,
            Kind::Ceiling => 12,
        }
    }

    /// Höhe über dem Boden, in der ein neues Gerät erscheint.
    pub fn default_height(self, room: &Room) -> f32 {
        match self {
            Kind::Ceiling => room.height - 0.05,
            Kind::Keyboard | Kind::Mouse => 0.77,
            Kind::Fan | Kind::Ram => 0.95,
            Kind::Strip => 1.2,
            Kind::Bulb => 1.2,
            Kind::MoodLamp => 0.62,
        }
    }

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FurnitureKind {
    Desk,
    Table,
    Sofa,
    Bed,
    Wardrobe,
    Shelf,
    Dresser,
    Tv,
    Monitor,
    PcCase,
    Piano,
    Window,
    Door,
}

impl FurnitureKind {
    pub const ALL: [FurnitureKind; 13] = [
        FurnitureKind::Desk,
        FurnitureKind::Table,
        FurnitureKind::Sofa,
        FurnitureKind::Bed,
        FurnitureKind::Wardrobe,
        FurnitureKind::Shelf,
        FurnitureKind::Dresser,
        FurnitureKind::Tv,
        FurnitureKind::Monitor,
        FurnitureKind::PcCase,
        FurnitureKind::Piano,
        FurnitureKind::Window,
        FurnitureKind::Door,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FurnitureKind::Desk => "Schreibtisch",
            FurnitureKind::Table => "Tisch",
            FurnitureKind::Sofa => "Sofa",
            FurnitureKind::Bed => "Bett",
            FurnitureKind::Wardrobe => "Schrank",
            FurnitureKind::Shelf => "Regal",
            FurnitureKind::Dresser => "Kommode",
            FurnitureKind::Tv => "Fernseher",
            FurnitureKind::Monitor => "Monitor",
            FurnitureKind::PcCase => "PC-Gehäuse",
            FurnitureKind::Piano => "Klavier",
            FurnitureKind::Window => "Fenster",
            FurnitureKind::Door => "Tür",
        }
    }

    /// Breite, Höhe, Tiefe eines neuen Stücks.
    pub fn default_size(self) -> Vec3 {
        match self {
            FurnitureKind::Desk => [1.6, 0.75, 0.75],
            FurnitureKind::Table => [1.2, 0.75, 0.8],
            FurnitureKind::Sofa => [1.8, 0.82, 0.86],
            FurnitureKind::Bed => [1.4, 0.8, 2.0],
            FurnitureKind::Wardrobe => [1.2, 2.0, 0.6],
            FurnitureKind::Shelf => [0.8, 1.8, 0.35],
            FurnitureKind::Dresser => [1.0, 0.5, 0.45],
            FurnitureKind::Tv => [1.2, 0.68, 0.04],
            FurnitureKind::Monitor => [0.82, 0.63, 0.18],
            FurnitureKind::PcCase => [0.24, 0.46, 0.45],
            FurnitureKind::Piano => [1.45, 1.1, 0.6],
            FurnitureKind::Window => [1.15, 1.06, 0.22],
            FurnitureKind::Door => [0.9, 2.05, 0.06],
        }
    }

    /// Abstand der Unterkante vom Boden bei einem neuen Stück.
    pub fn default_elevation(self) -> f32 {
        match self {
            FurnitureKind::Tv => 0.8,
            FurnitureKind::Monitor | FurnitureKind::PcCase => 0.75,
            FurnitureKind::Window => 0.9,
            _ => 0.0,
        }
    }
}

/// Ein Möbelstück: Mitte der Grundfläche, Unterkante als Höhe, Drehung, Maße.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Furniture {
    pub kind: FurnitureKind,
    pub position: Vec3,
    pub yaw: f32,
    pub size: Vec3,
}

impl Furniture {
    pub fn new(kind: FurnitureKind, x: f32, z: f32) -> Self {
        Furniture {
            kind,
            position: [x, kind.default_elevation(), z],
            yaw: 0.0,
            size: kind.default_size(),
        }
    }

    /// Werte aus Datei oder Bedienung auf Sinnvolles begrenzen.
    pub fn limit(&mut self, room: &Room) {
        self.size = self.size.map(|v| v.clamp(0.02, 5.0));
        self.yaw = self.yaw.clamp(0.0, 360.0);
        self.move_by([0.0; 3], room);
    }

    pub fn move_by(&mut self, delta: Vec3, room: &Room) {
        let mut place = Placement::new(self.position, 0.0);
        place.move_by(delta, room);
        self.position = place.position;
    }

    pub fn top(&self) -> f32 {
        self.position[1] + self.size[1]
    }

    /// Ob ein Punkt auf diesem Stück liegt oder steht.
    pub fn carries(&self, point: Vec3) -> bool {
        let (sin, cos) = self.yaw.to_radians().sin_cos();
        let (dx, dz) = (point[0] - self.position[0], point[2] - self.position[2]);
        let (x, z) = (dx * cos - dz * sin, dx * sin + dz * cos);
        x.abs() <= self.size[0] / 2.0
            && z.abs() <= self.size[2] / 2.0
            && point[1] >= self.top() - 0.05
            && point[1] <= self.top() + 0.6
    }
}

/// Das Beispielzimmer für den ersten Start.
pub fn example_furniture() -> Vec<Furniture> {
    use FurnitureKind as K;
    let at = |kind: K, position: Vec3, yaw: f32, size: Vec3| Furniture {
        kind,
        position,
        yaw,
        size,
    };
    let usual = |kind: K, position: Vec3, yaw: f32| at(kind, position, yaw, kind.default_size());
    vec![
        at(K::Desk, [0.75, 0.0, -1.5], 0.0, [1.9, 0.75, 0.75]),
        usual(K::Monitor, [0.45, 0.75, -1.72], 0.0),
        at(K::PcCase, [1.45, 0.75, -1.58], 0.0, [0.24, 0.46, 0.28]),
        usual(K::Window, [-1.05, 0.89, -1.89], 0.0),
        usual(K::Tv, [-2.47, 0.81, -0.3], 90.0),
        at(K::Dresser, [-2.25, 0.0, -0.3], 90.0, [1.5, 0.5, 0.45]),
        usual(K::Sofa, [-0.9, 0.0, 1.28], 180.0),
        at(K::Dresser, [-2.1, 0.0, -1.65], 0.0, [0.4, 0.5, 0.4]),
        at(K::Dresser, [2.15, 0.0, -1.65], 0.0, [0.4, 0.5, 0.4]),
        usual(K::Piano, [2.14, 0.0, 0.45], 270.0),
    ]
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
    fn things_on_furniture_are_recognised() {
        let desk = &example_furniture()[0];
        assert!(desk.carries([0.45, 0.77, -1.28]));
        assert!(!desk.carries([0.45, 0.0, -1.28]));
        assert!(!desk.carries([-2.0, 0.77, -1.28]));
    }

    #[test]
    fn moving_stays_in_the_room() {
        let mut p = Placement::new([0.0, 1.0, 0.0], 0.0);
        p.move_by([99.0, -99.0, -99.0], &Room::default());
        assert_eq!(p.position, [2.5, 0.0, -2.0]);
    }
}
