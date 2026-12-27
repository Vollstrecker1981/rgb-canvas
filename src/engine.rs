//! Berechnet pro Bild die Farbe jeder LED.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::backend::{Backend, DeviceInfo};
use crate::effects::{Effect, Rgb};
use crate::layout::{self, Furniture, Kind, Placement, Room, Vec3};

const FRAME: Duration = Duration::from_millis(33);
const IDENTIFY_SECONDS: f32 = 2.0;

#[derive(Clone)]
pub struct Device {
    pub info: DeviceInfo,
    pub placement: Placement,
    pub enabled: bool,
    local: Vec<Vec3>,
    identify_until: f32,
}

impl Device {
    fn new(info: DeviceInfo) -> Self {
        Device {
            local: info.kind.led_positions(info.leds),
            placement: info.placement,
            info,
            enabled: true,
            identify_until: 0.0,
        }
    }
}

pub struct Scene {
    pub room: Room,
    pub devices: Vec<Device>,
    pub furniture: Vec<Furniture>,
    /// Namen entfernter Beispiel- bzw. Hardwaregeräte.
    pub removed: BTreeSet<String>,
    pub effect: Effect,
    pub color: Rgb,
    pub speed: f32,
    pub brightness: f32,
    pub power: bool,
    /// Effektzeit; läuft mit dem Tempo, damit Tempowechsel nicht springen.
    pub phase: f32,
    /// Echte Sekunden seit dem Start.
    pub clock: f32,
    /// Zuletzt berechnete Farben, je Gerät.
    pub frame: Vec<Vec<Rgb>>,
}

impl Scene {
    pub fn new(infos: Vec<DeviceInfo>) -> Self {
        let devices: Vec<Device> = infos.into_iter().map(Device::new).collect();
        let mut scene = Scene {
            room: Room::default(),
            frame: Vec::new(),
            devices,
            furniture: layout::example_furniture(),
            removed: BTreeSet::new(),
            effect: Effect::Rainbow,
            color: Rgb(0, 170, 255),
            speed: 1.0,
            brightness: 1.0,
            power: true,
            phase: 0.0,
            clock: 0.0,
        };
        scene.advance(0.0);
        scene
    }

    /// LED-Positionen eines Geräts im Raum, in Metern.
    pub fn led_positions(&self, device: usize) -> impl Iterator<Item = Vec3> + '_ {
        let d = &self.devices[device];
        d.local.iter().map(|&p| d.placement.map(p))
    }

    pub fn led_count(&self, device: usize) -> usize {
        self.devices[device].local.len()
    }

    /// Ein von Hand hinzugefügtes Gerät; gibt seinen Platz in der Liste zurück.
    pub fn add_device(&mut self, info: DeviceInfo) -> usize {
        self.removed.remove(&info.name);
        self.devices.push(Device::new(info));
        self.advance(0.0);
        self.devices.len() - 1
    }

    pub fn new_device(&mut self, kind: Kind) -> usize {
        let name = self.free_name(kind.name());
        let height = kind.default_height(&self.room);
        let (low, high) = self.room.bounds();
        let [x, z] = self
            .room
            .keep_inside((low[0] + high[0]) / 2.0, (low[1] + high[1]) / 2.0);
        self.add_device(DeviceInfo {
            name,
            kind,
            leds: kind.default_leds(),
            placement: Placement::new([x, height, z], 0.0),
            added: true,
        })
    }

    /// `base`, oder mit der nächsten freien Nummer dahinter.
    fn free_name(&self, base: &str) -> String {
        let taken = |name: &str| self.devices.iter().any(|d| d.info.name == name);
        let mut name = base.to_string();
        let mut number = 2;
        while taken(&name) {
            name = format!("{base} {number}");
            number += 1;
        }
        name
    }

    pub fn remove_device(&mut self, device: usize) {
        if device >= self.devices.len() {
            return;
        }
        let info = self.devices.remove(device).info;
        if !info.added {
            self.removed.insert(info.name);
        }
        self.advance(0.0);
    }

    /// Umbenennen. Leere und vergebene Namen werden abgelehnt. Ein umbenanntes
    /// Gerät gilt als selbst angelegt, der alte Name als entfernt.
    pub fn rename_device(&mut self, device: usize, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || self.devices.iter().any(|d| d.info.name == name) {
            return false;
        }
        let Some(d) = self.devices.get_mut(device) else {
            return false;
        };
        if !d.info.added {
            self.removed.insert(d.info.name.clone());
            d.info.added = true;
        }
        self.removed.remove(name);
        d.info.name = name.into();
        true
    }

    pub fn led_count_of(&self, device: &Device) -> usize {
        device.local.len()
    }

    /// Gerät kurz weiß blinken lassen, um es wiederzufinden.
    pub fn identify(&mut self, device: usize) {
        if let Some(d) = self.devices.get_mut(device) {
            d.identify_until = self.clock + IDENTIFY_SECONDS;
        }
    }

    /// Zeit um `dt` Sekunden weiterstellen und ein neues Bild berechnen.
    pub fn advance(&mut self, dt: f32) {
        self.clock += dt;
        self.phase += dt * self.speed;
        self.frame = (0..self.devices.len()).map(|i| self.colors(i)).collect();
    }

    fn colors(&self, device: usize) -> Vec<Rgb> {
        let d = &self.devices[device];
        if self.clock < d.identify_until {
            let on = ((self.clock * 4.0) as u32).is_multiple_of(2);
            let c = if on {
                Rgb(255, 255, 255)
            } else {
                Rgb::default()
            };
            return vec![c; d.local.len()];
        }
        if !self.power || !d.enabled {
            return vec![Rgb::default(); d.local.len()];
        }
        self.led_positions(device)
            .map(|p| {
                self.effect
                    .color(self.room.normalize(p), self.phase, self.color)
                    .scale(self.brightness)
            })
            .collect()
    }
}

/// Render-Schleife in einem eigenen Thread, damit die Oberfläche nie wartet.
pub fn start(mut backend: Box<dyn Backend>) -> Arc<Mutex<Scene>> {
    let scene = Arc::new(Mutex::new(Scene::new(backend.devices())));
    let shared = Arc::downgrade(&scene);
    std::thread::spawn(move || {
        let mut last = Instant::now();
        while let Some(scene) = shared.upgrade() {
            let now = Instant::now();
            let frame = {
                let mut s = scene.lock().expect("Scene-Lock");
                s.advance((now - last).as_secs_f32());
                s.frame.clone()
            };
            last = now;
            // Ohne gehaltene Sperre senden: die Hardware darf langsam sein.
            for (i, colors) in frame.iter().enumerate() {
                backend.set_colors(i, colors);
            }
            std::thread::sleep(FRAME.saturating_sub(now.elapsed()));
        }
    });
    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::FakeBackend;

    fn scene() -> Scene {
        Scene::new(FakeBackend.devices())
    }

    #[test]
    fn frame_matches_led_counts() {
        let s = scene();
        assert_eq!(s.frame.len(), 10);
        assert_eq!(s.frame[0].len(), 108);
    }

    #[test]
    fn power_off_and_disabled_are_black() {
        let mut s = scene();
        s.devices[1].enabled = false;
        s.advance(0.1);
        assert!(s.frame[1].iter().all(|&c| c == Rgb::default()));
        assert!(s.frame[0].iter().any(|&c| c != Rgb::default()));
        s.power = false;
        s.advance(0.1);
        assert!(s.frame.iter().flatten().all(|&c| c == Rgb::default()));
    }

    #[test]
    fn identify_overrides_power_and_ends() {
        let mut s = scene();
        s.power = false;
        s.identify(2);
        s.advance(0.1);
        assert!(s.frame[2].iter().all(|&c| c == Rgb(255, 255, 255)));
        s.advance(IDENTIFY_SECONDS);
        assert!(s.frame[2].iter().all(|&c| c == Rgb::default()));
    }

    #[test]
    fn brightness_scales() {
        let mut s = scene();
        s.effect = Effect::Solid;
        s.color = Rgb(200, 100, 0);
        s.brightness = 0.5;
        s.advance(0.1);
        assert_eq!(s.frame[0][0], Rgb(100, 50, 0));
    }
}
