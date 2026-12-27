//! Zugriff auf die Hardware. Bisher nur simulierte Geräte.

use crate::effects::Rgb;
use crate::layout::Shape;

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub name: String,
    pub kind: String,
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
        let device = |name: &str, kind: &str, shape| DeviceInfo {
            name: name.into(),
            kind: kind.into(),
            shape,
        };
        vec![
            device(
                "Tastatur",
                "Tastatur",
                Shape::Matrix {
                    columns: 18,
                    rows: 6,
                },
            ),
            device("Maus", "Maus", Shape::Ring { leds: 8 }),
            device("Gehäuselüfter", "Lüfter", Shape::Ring { leds: 16 }),
            device(
                "Arbeitsspeicher",
                "RAM",
                Shape::Matrix {
                    columns: 2,
                    rows: 8,
                },
            ),
            device("LED-Streifen", "Streifen", Shape::Strip { leds: 30 }),
        ]
    }

    fn set_colors(&mut self, _device: usize, _colors: &[Rgb]) {}
}
