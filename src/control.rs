//! Gemeinsame Steuerschnittstelle. Die Oberfläche nutzt sie heute; MCP-Server und
//! Home Assistant sollen später genau dieselben Befehle verwenden.

use crate::effects::{Effect, Rgb};
use crate::engine::Scene;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Command {
    SetEffect(Effect),
    SetColor(Rgb),
    SetSpeed(f32),
    SetBrightness(f32),
    SetPower(bool),
    EnableDevice(usize, bool),
    Identify(usize),
    /// Echte Lampen steuern oder in Ruhe lassen.
    SetLampControl(bool),
}
// Standorte ändert vorerst nur die Oberfläche direkt an der Szene.

impl Scene {
    /// Befehl ausführen. Werte außerhalb des Bereichs werden begrenzt,
    /// unbekannte Geräte ignoriert.
    pub fn apply(&mut self, command: Command) {
        match command {
            Command::SetEffect(effect) => self.effect = effect,
            Command::SetColor(color) => self.color = color,
            Command::SetSpeed(speed) => self.speed = speed.clamp(0.1, 3.0),
            Command::SetBrightness(value) => self.brightness = value.clamp(0.0, 1.0),
            Command::SetPower(on) => self.power = on,
            Command::EnableDevice(device, on) => {
                if let Some(d) = self.devices.get_mut(device) {
                    d.enabled = on;
                }
            }
            Command::Identify(device) => self.identify(device),
            Command::SetLampControl(on) => self.lamps_on = on,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, FakeBackend};

    #[test]
    fn values_are_limited_and_unknown_devices_ignored() {
        let mut scene = Scene::new(FakeBackend.devices());
        scene.apply(Command::SetBrightness(7.0));
        scene.apply(Command::SetSpeed(-1.0));
        scene.apply(Command::EnableDevice(99, false));
        assert_eq!((scene.brightness, scene.speed), (1.0, 0.1));
    }
}
