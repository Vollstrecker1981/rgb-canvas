//! Ein Effekt ist eine Funktion: Ort auf der Fläche und Zeit ergeben eine Farbe.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn scale(self, factor: f32) -> Rgb {
        let f = factor.clamp(0.0, 1.0);
        let s = |c: u8| (c as f32 * f).round() as u8;
        Rgb(s(self.0), s(self.1), s(self.2))
    }

    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }

    /// Farbton 0..1 bei voller Sättigung und Helligkeit.
    pub fn hue(h: f32) -> Rgb {
        let c = |n: f32| {
            let k = (n + h.rem_euclid(1.0) * 6.0) % 6.0;
            ((1.0 - k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
        };
        Rgb(c(5.0), c(3.0), c(1.0))
    }
}

/// Farbverlauf über eine Liste von Stützfarben, zyklisch.
fn gradient(stops: &[Rgb], t: f32) -> Rgb {
    let p = t.rem_euclid(1.0) * stops.len() as f32;
    let i = p as usize % stops.len();
    stops[i].mix(stops[(i + 1) % stops.len()], p.fract())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Rainbow,
    Aurora,
    Ocean,
    Lava,
    Rings,
    Breathing,
    Solid,
}

impl Effect {
    pub const ALL: [Effect; 7] = [
        Effect::Rainbow,
        Effect::Aurora,
        Effect::Ocean,
        Effect::Lava,
        Effect::Rings,
        Effect::Breathing,
        Effect::Solid,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Effect::Rainbow => "Regenbogen",
            Effect::Aurora => "Polarlicht",
            Effect::Ocean => "Ozean",
            Effect::Lava => "Lava",
            Effect::Rings => "Wellenringe",
            Effect::Breathing => "Atmen",
            Effect::Solid => "Einfarbig",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Effect::Rainbow => "Alle Farben ziehen vorbei",
            Effect::Aurora => "Grün und Violett wabern langsam",
            Effect::Ocean => "Ruhige Blautöne in Bewegung",
            Effect::Lava => "Warmes Glühen in Rot und Orange",
            Effect::Rings => "Kreise aus der Mitte",
            Effect::Breathing => "Sanft heller und dunkler",
            Effect::Solid => "Eine Farbe auf allen Geräten",
        }
    }

    /// Ob die gewählte Farbe den Effekt beeinflusst.
    pub fn uses_color(self) -> bool {
        matches!(self, Effect::Rings | Effect::Breathing | Effect::Solid)
    }

    /// Farbe am Ort (x, y) in 0..1 zum Zeitpunkt t (Sekunden mal Tempo).
    pub fn color(self, x: f32, y: f32, t: f32, color: Rgb) -> Rgb {
        use std::f32::consts::TAU;
        let wave = |v: f32| 0.5 + 0.5 * (v * TAU).sin();
        match self {
            Effect::Rainbow => Rgb::hue(x * 0.8 + y * 0.2 - t * 0.15),
            Effect::Aurora => {
                let n = wave(x * 0.9 + t * 0.07 + 0.25 * wave(y * 1.3 - t * 0.11));
                let base = Rgb(20, 230, 140).mix(Rgb(140, 40, 255), n);
                base.scale(0.35 + 0.65 * wave(x * 1.7 - y * 0.8 + t * 0.13))
            }
            Effect::Ocean => gradient(
                &[
                    Rgb(0, 30, 110),
                    Rgb(0, 120, 220),
                    Rgb(0, 220, 200),
                    Rgb(0, 80, 180),
                ],
                x * 0.6 + 0.15 * wave(y + t * 0.1) - t * 0.08,
            ),
            Effect::Lava => {
                let n = 0.5 * wave(x * 1.4 + t * 0.09) + 0.5 * wave(y * 1.9 - t * 0.14 + x);
                if n < 0.5 {
                    Rgb(70, 0, 0).mix(Rgb(230, 30, 0), n * 2.0)
                } else {
                    Rgb(230, 30, 0).mix(Rgb(255, 170, 0), n * 2.0 - 1.0)
                }
            }
            Effect::Rings => {
                let d = ((x - 0.5) * crate::layout::ASPECT).hypot(y - 0.5);
                color.scale(0.08 + 0.92 * wave(d * 2.2 - t * 0.6).powi(3))
            }
            Effect::Breathing => color.scale(0.1 + 0.9 * wave(t * 0.25)),
            Effect::Solid => color,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_primaries() {
        assert_eq!(Rgb::hue(0.0), Rgb(255, 0, 0));
        assert_eq!(Rgb::hue(1.0 / 3.0), Rgb(0, 255, 0));
        assert_eq!(Rgb::hue(2.0 / 3.0), Rgb(0, 0, 255));
    }

    #[test]
    fn solid_returns_chosen_color() {
        assert_eq!(
            Effect::Solid.color(0.3, 0.7, 9.0, Rgb(1, 2, 3)),
            Rgb(1, 2, 3)
        );
    }
}
