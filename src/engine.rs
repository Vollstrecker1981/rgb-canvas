//! Berechnet pro Bild die Farbe jeder LED.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::backend::{Backend, DeviceInfo};
use crate::effects::{Effect, Rgb};
use crate::ha::Light;
use crate::lamps::{Link, Pace};
use crate::layout::{self, Furniture, Kind, Placement, Room, Vec3};
use crate::openrgb::Found;

const FRAME: Duration = Duration::from_millis(33);
const IDENTIFY_SECONDS: f32 = 2.0;

#[derive(Clone)]
pub struct Device {
    pub info: DeviceInfo,
    /// Verbundene Lampe in Home Assistant.
    pub lamp: Option<Link>,
    /// Verbundenes Gerät am PC (über OpenRGB).
    pub pc: Option<Found>,
    /// Wie oft das Gerät am PC neue Farben bekommt; ohne Angabe je nach Art.
    pub pc_pace: Option<Pace>,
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
            lamp: None,
            pc: None,
            pc_pace: None,
            enabled: true,
            identify_until: 0.0,
        }
    }

    /// Mäuse vertragen schnelle Folgen schlecht und flackern dann.
    pub fn pc_pace(&self) -> Pace {
        self.pc_pace.unwrap_or(match self.info.kind {
            Kind::Mouse => Pace::Normal,
            _ => Pace::Fast,
        })
    }

    /// Mit einem Gerät am PC verbinden: seine LED-Zahl und Lage gelten dann.
    pub fn connect_pc(&mut self, found: &Found) {
        let mut found = found.clone();
        found.leds = found.leds.clamp(1, 1000);
        if found.shape.len() != found.leds {
            found.shape.clear();
        }
        self.info.leds = found.leds;
        // Drei Zonen einer Maus liegen links, hinten und rechts, nicht im Kreis.
        self.local = if found.shape.is_empty() && self.info.kind == Kind::Mouse && found.leds == 3 {
            self.info
                .kind
                .shaped_positions(&[[-0.38, 0.0], [0.0, 0.38], [0.38, 0.0]])
        } else if found.shape.is_empty() {
            self.info.kind.led_positions(found.leds)
        } else {
            self.info.kind.shaped_positions(&found.shape)
        };
        self.pc = Some(found);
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
    /// Ob verbundene echte Lampen dem Effekt folgen. Nie gespeichert.
    pub lamps_on: bool,
    /// Nur im Dienst: ob schon ein Raum von der App kam.
    pub has_room: bool,
    /// Ein Dienst steuert die Lampen; dann fasst diese App sie nicht an.
    pub remote: bool,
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
            lamps_on: false,
            has_room: false,
            remote: false,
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

    pub fn pc_device_of(&self, id: &str) -> Option<usize> {
        self.devices
            .iter()
            .position(|d| d.pc.as_ref().is_some_and(|p| p.id == id))
    }

    /// Ein Gerät vom PC in den Raum stellen. Ein gleichnamiges oder, bei Tastatur,
    /// Maus, Lüfter und RAM, gleichartiges Vorschaugerät wird dabei zum echten.
    pub fn add_pc(&mut self, found: &Found) -> usize {
        if let Some(i) = self.pc_device_of(&found.id) {
            return i;
        }
        let free = |d: &Device| d.pc.is_none() && d.lamp.is_none() && d.info.kind == found.kind;
        let own_kind = matches!(
            found.kind,
            Kind::Keyboard | Kind::Mouse | Kind::Fan | Kind::Ram
        );
        let existing = self
            .devices
            .iter()
            .position(|d| free(d) && d.info.name == found.name)
            .or_else(|| self.devices.iter().position(free).filter(|_| own_kind));
        let i = existing.unwrap_or_else(|| {
            let i = self.new_device(found.kind);
            let name = self.free_name(&found.name);
            self.rename_device(i, &name);
            i
        });
        self.devices[i].connect_pc(found);
        self.advance(0.0);
        i
    }

    /// Eine Lampe aus Home Assistant in den Raum stellen. Ein gleichnamiges, noch
    /// nicht verbundenes Gerät wird verbunden und behält seinen Platz.
    pub fn add_lamp(&mut self, light: &Light) -> usize {
        if let Some(i) = self.device_of(&light.entity) {
            return i;
        }
        let link = Link {
            entity: light.entity.clone(),
            pace: Pace::for_platform(&light.platform),
        };
        let wanted = light.name.trim().to_lowercase();
        let same = self
            .devices
            .iter()
            .position(|d| d.lamp.is_none() && d.info.name.to_lowercase() == wanted);
        let i = same.unwrap_or_else(|| {
            let has = |words: &[&str]| words.iter().any(|w| wanted.contains(w));
            let kind = if has(&["decke", "ceiling"]) {
                Kind::Ceiling
            } else if has(&["strip", "streifen", "tv", "klavier", "ambi"]) {
                Kind::Strip
            } else {
                Kind::Bulb
            };
            let i = self.new_device(kind);
            let name = self.free_name(light.name.trim());
            self.devices[i].info.name.clone_from(&name);
            self.removed.remove(&name);
            // Neue nebeneinander, damit sie sich nicht verdecken.
            let step = (self.devices.iter().filter(|d| d.lamp.is_some()).count() % 7) as f32;
            let room = self.room.clone();
            self.devices[i]
                .placement
                .move_by([step * 0.3 - 0.9, 0.0, 0.0], &room);
            self.devices[i].info.placement = self.devices[i].placement;
            i
        });
        self.devices[i].lamp = Some(link);
        self.advance(0.0);
        i
    }

    /// Das Gerät im Raum, das mit dieser Lampe verbunden ist.
    pub fn device_of(&self, entity: &str) -> Option<usize> {
        self.devices
            .iter()
            .position(|d| d.lamp.as_ref().is_some_and(|l| l.entity == entity))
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

    /// Seit wie vielen Sekunden das Gerät zum Wiederfinden blinkt.
    pub fn identifying(&self, device: usize) -> Option<f32> {
        let until = self.devices.get(device)?.identify_until;
        (self.clock < until).then_some(IDENTIFY_SECONDS - (until - self.clock))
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
    fn a_pc_keyboard_replaces_the_preview_one_and_survives_saving() {
        let found = Found {
            id: "Board SN1".into(),
            name: "Board".into(),
            kind: Kind::Keyboard,
            leds: 3,
            shape: vec![[-0.5, -0.5], [0.0, 0.0], [0.5, 0.5]],
        };
        let mut scene = Scene::new(FakeBackend.devices());
        let count = scene.devices.len();
        assert_eq!(scene.add_pc(&found), 0);
        assert_eq!(scene.add_pc(&found), 0);
        assert_eq!(scene.devices[0].pc_pace(), Pace::Fast);
        assert_eq!(scene.devices[1].pc_pace(), Pace::Normal);
        scene.devices[0].pc_pace = Some(Pace::Slow);
        assert_eq!((scene.devices.len(), scene.led_count(0)), (count, 3));
        let saved = crate::config::Settings::capture(&scene, None);
        let mut again = Scene::new(FakeBackend.devices());
        saved.apply(&mut again);
        assert_eq!(again.pc_device_of("Board SN1"), Some(0));
        assert_eq!(again.devices[0].pc_pace(), Pace::Slow);
        assert_eq!(
            again.led_positions(0).collect::<Vec<_>>(),
            scene.led_positions(0).collect::<Vec<_>>()
        );
        let strip = Found {
            id: "Leiste".into(),
            name: "Leiste".into(),
            kind: Kind::Strip,
            leds: 8,
            shape: Vec::new(),
        };
        // Die Vorschau-Streifen stehen für Lampen im Zimmer und bleiben.
        assert_eq!(scene.add_pc(&strip), count);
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
    fn lamps_link_to_namesakes_or_become_new_devices() {
        let mut s = scene();
        let light = |entity: &str, name: &str| Light {
            entity: entity.into(),
            name: name.into(),
            area: String::new(),
            platform: "yeelight".into(),
            color: true,
            dimmable: true,
            transition: true,
        };
        assert_eq!(s.add_lamp(&light("light.sofa", "sofa light")), 5);
        assert_eq!(s.devices.len(), 10);
        let strip = s.add_lamp(&light("light.ambi", "Ambilight"));
        assert_eq!(s.devices[strip].info.kind, Kind::Strip);
        assert_eq!(s.add_lamp(&light("light.ambi", "Ambilight")), strip);
        assert_eq!(s.devices.len(), 11);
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
