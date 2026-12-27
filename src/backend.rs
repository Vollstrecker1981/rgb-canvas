//! Zugriff auf die Hardware. Bisher nur simulierte Geräte.

use crate::effects::Rgb;
use crate::layout::{Kind, Placement};

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub name: String,
    pub kind: Kind,
    pub leds: usize,
    /// Standort beim ersten Start.
    pub placement: Placement,
    /// Von Hand hinzugefügt, nicht vom Backend gemeldet.
    pub added: bool,
}

pub trait Backend: Send {
    fn devices(&self) -> Vec<DeviceInfo>;
    fn set_colors(&mut self, device: usize, colors: &[Rgb]);
}

/// Simulierte Geräte für Entwicklung und Tests ohne Hardware: ein Wohnzimmer
/// mit PC-Arbeitsplatz.
#[derive(Default)]
pub struct FakeBackend;

impl Backend for FakeBackend {
    fn devices(&self) -> Vec<DeviceInfo> {
        let device = |name: &str, kind, leds, position, yaw, scale| DeviceInfo {
            name: name.into(),
            kind,
            leds,
            placement: Placement {
                scale,
                ..Placement::new(position, yaw)
            },
            added: false,
        };
        vec![
            device(
                "Tastatur",
                Kind::Keyboard,
                108,
                [0.45, 0.77, -1.28],
                0.0,
                1.0,
            ),
            device("Maus", Kind::Mouse, 8, [0.86, 0.77, -1.28], 0.0, 1.0),
            device(
                "Gehäuselüfter",
                Kind::Fan,
                16,
                [1.45, 0.88, -1.43],
                0.0,
                1.0,
            ),
            device(
                "Arbeitsspeicher",
                Kind::Ram,
                16,
                [1.45, 1.08, -1.43],
                0.0,
                1.0,
            ),
            device(
                "TV Moodlights",
                Kind::Strip,
                30,
                [-2.42, 1.45, -0.3],
                90.0,
                1.3,
            ),
            device("Sofa Light", Kind::Bulb, 1, [-2.15, 1.35, 1.25], 0.0, 1.0),
            device(
                "Moodlight 1",
                Kind::MoodLamp,
                1,
                [-2.1, 0.62, -1.65],
                0.0,
                1.0,
            ),
            device(
                "Moodlight 2",
                Kind::MoodLamp,
                1,
                [2.15, 0.62, -1.65],
                0.0,
                1.0,
            ),
            device(
                "Fensterbanklicht",
                Kind::Bulb,
                1,
                [-1.05, 0.99, -1.86],
                0.0,
                0.8,
            ),
            device("Klavier", Kind::Strip, 10, [2.2, 1.14, 0.45], 90.0, 1.0),
        ]
    }

    fn set_colors(&mut self, _device: usize, _colors: &[Rgb]) {}
}
