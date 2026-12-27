//! Zugriff auf die Hardware. Bisher nur simulierte Geräte.

use crate::effects::Rgb;
use crate::layout::Shape;

/// Art des Geräts; bestimmt, wie es auf der Fläche gezeichnet wird.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyboard,
    Mouse,
    Fan,
    Ram,
    Strip,
    Other,
}

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub name: String,
    pub kind: Kind,
    pub shape: Shape,
}

pub trait Backend: Send {
    fn devices(&self) -> Vec<DeviceInfo>;
    fn set_colors(&mut self, device: usize, colors: &[Rgb]);
}

/// Simulierte Geräte für Entwicklung und Tests ohne Hardware.
#[derive(Default)]
pub struct FakeBackend;

impl Backend for FakeBackend {
    fn devices(&self) -> Vec<DeviceInfo> {
        let device = |name: &str, kind, shape| DeviceInfo {
            name: name.into(),
            kind,
            shape,
        };
        vec![
            device(
                "Tastatur",
                Kind::Keyboard,
                Shape::Matrix {
                    columns: 18,
                    rows: 6,
                },
            ),
            device("Maus", Kind::Mouse, Shape::Ring { leds: 8 }),
            device("Gehäuselüfter", Kind::Fan, Shape::Ring { leds: 16 }),
            device(
                "Arbeitsspeicher",
                Kind::Ram,
                Shape::Matrix {
                    columns: 2,
                    rows: 8,
                },
            ),
            device("LED-Streifen", Kind::Strip, Shape::Strip { leds: 30 }),
        ]
    }

    fn set_colors(&mut self, _device: usize, _colors: &[Rgb]) {}
}
