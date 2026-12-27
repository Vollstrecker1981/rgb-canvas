//! Zustand und Befehle des Dienstes, der ohne die PC-App läuft.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::backend::{Backend, FakeBackend};
use crate::config::{self, Settings};
use crate::control::Command;
use crate::effects::{Effect, Rgb};
use crate::engine::Scene;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceState {
    pub name: String,
    /// Mit einer echten Lampe verbunden.
    pub lamp: bool,
    pub on: bool,
    /// Blinkt gerade zum Wiederfinden.
    #[serde(default)]
    pub blink: bool,
}

/// Was der Dienst an Webseite und App meldet.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub version: String,
    pub effect: Option<Effect>,
    pub color: Rgb,
    pub speed: f32,
    pub brightness: f32,
    pub power: bool,
    pub lamps_on: bool,
    /// Effektzeit, damit die Vorschau der App im Takt läuft.
    pub phase: f32,
    /// Verbindung zu Home Assistant steht.
    pub connected: bool,
    /// Meldung zur Verbindung, leer wenn alles gut ist.
    pub message: String,
    /// Mit Home Assistant verbundene Lampen im Raum.
    pub lamps: usize,
    /// Fehlt bei älteren Versionen des Dienstes.
    #[serde(default)]
    pub devices: Vec<DeviceState>,
}

impl Report {
    /// Lichtzustand der Szene; Angaben zur Verbindung bleiben leer.
    pub fn capture(scene: &Scene) -> Report {
        Report {
            version: env!("RGB_CANVAS_VERSION").into(),
            effect: Some(scene.effect),
            color: scene.color,
            speed: scene.speed,
            brightness: scene.brightness,
            power: scene.power,
            lamps_on: scene.lamps_on,
            phase: scene.phase,
            connected: false,
            message: String::new(),
            lamps: scene.devices.iter().filter(|d| d.lamp.is_some()).count(),
            devices: scene
                .devices
                .iter()
                .enumerate()
                .map(|(i, d)| DeviceState {
                    name: d.info.name.clone(),
                    lamp: d.lamp.is_some(),
                    on: d.enabled,
                    blink: scene.identifying(i).is_some(),
                })
                .collect(),
        }
    }

    /// Den gemeldeten Lichtzustand in die Vorschau übernehmen.
    pub fn show_in(&self, scene: &mut Scene) {
        if let Some(effect) = self.effect {
            scene.effect = effect;
        }
        scene.color = self.color;
        scene.speed = self.speed;
        scene.brightness = self.brightness;
        scene.power = self.power;
        scene.lamps_on = self.lamps_on;
        scene.phase = self.phase;
        for state in &self.devices {
            let Some(i) = scene.devices.iter().position(|d| d.info.name == state.name) else {
                continue;
            };
            scene.devices[i].enabled = state.on;
            if state.blink && scene.identifying(i).is_none() {
                scene.identify(i);
            }
        }
    }
}

/// Befehl von außen. Wer die Lampen einschaltet, will Licht sehen.
pub fn command(scene: &mut Scene, command: Command) {
    if command == Command::SetLampControl(true) {
        scene.apply(Command::SetPower(true));
    }
    scene.apply(command);
}

/// Ein einzelnes Gerät schalten; unbekannte Namen gibt es als `false` zurück.
pub fn enable(scene: &mut Scene, name: &str, on: bool) -> bool {
    match scene.devices.iter_mut().find(|d| d.info.name == name) {
        Some(device) => {
            device.enabled = on;
            true
        }
        None => false,
    }
}

/// Raum, Möbel und Geräte der App übernehmen; der Lichtzustand bleibt.
pub fn take_room(scene: &mut Scene, mut settings: Settings) {
    settings.effect = scene.effect;
    settings.color = scene.color;
    settings.speed = scene.speed;
    settings.brightness = scene.brightness;
    settings.power = scene.power;
    let mut fresh = Scene::new(FakeBackend.devices());
    settings.apply(&mut fresh);
    // Ein und aus gehört zum Lichtzustand, sobald der Dienst den Raum kennt.
    if scene.has_room {
        for device in &mut fresh.devices {
            if let Some(old) = scene
                .devices
                .iter()
                .find(|d| d.info.name == device.info.name)
            {
                device.enabled = old.enabled;
            }
        }
    }
    scene.has_room = true;
    scene.room = fresh.room;
    scene.furniture = fresh.furniture;
    scene.devices = fresh.devices;
    scene.removed = fresh.removed;
    scene.advance(0.0);
}

/// Was der Dienst über einen Neustart behält.
#[derive(Serialize, Deserialize)]
struct Stored {
    settings: Settings,
    lamps_on: bool,
    #[serde(default)]
    has_room: bool,
}

/// Speichert in `dienst-stand.json`, sobald sich etwas geändert hat.
pub struct Store {
    path: PathBuf,
    saved: String,
}

impl Store {
    pub fn open(folder: &Path, scene: &mut Scene) -> Store {
        let path = folder.join("dienst-stand.json");
        if let Some(stored) = config::load_private::<Stored>(&path) {
            stored.settings.apply(scene);
            scene.lamps_on = stored.lamps_on;
            scene.has_room = stored.has_room;
        }
        Store {
            path,
            saved: String::new(),
        }
    }

    pub fn save(&mut self, scene: &Mutex<Scene>) {
        let stored = {
            let scene = scene.lock().expect("Scene-Lock");
            Stored {
                settings: Settings::capture(&scene, None),
                lamps_on: scene.lamps_on,
                has_room: scene.has_room,
            }
        };
        let Ok(text) = serde_json::to_string(&stored) else {
            return;
        };
        if text == self.saved {
            return;
        }
        match config::save_private(&self.path, &stored) {
            Ok(()) => self.saved = text,
            Err(error) => eprintln!("Stand nicht gespeichert: {error}"),
        }
    }
}

/// Gemeinsame Sicht auf Szene und Verbindung für Webserver und Dienst.
#[derive(Clone)]
pub struct Shared {
    pub scene: Arc<Mutex<Scene>>,
    /// (verbunden, Meldung)
    pub link: Arc<Mutex<(bool, String)>>,
}

impl Shared {
    pub fn report(&self) -> Report {
        let mut report = Report::capture(&self.scene.lock().expect("Scene-Lock"));
        let link = self.link.lock().expect("Link-Lock");
        report.connected = link.0;
        report.message.clone_from(&link.1);
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Kind;

    fn scene() -> Scene {
        Scene::new(FakeBackend.devices())
    }

    #[test]
    fn switching_lamps_on_also_switches_the_light_on() {
        let mut s = scene();
        s.power = false;
        command(&mut s, Command::SetLampControl(true));
        assert!(s.power && s.lamps_on);
    }

    #[test]
    fn room_is_taken_over_but_not_the_light_state() {
        let mut app = scene();
        app.effect = Effect::Lava;
        app.new_device(Kind::Bulb);
        app.remove_device(1);
        let mut service = scene();
        service.effect = Effect::Ocean;
        service.lamps_on = true;
        take_room(&mut service, Settings::capture(&app, None));
        assert_eq!(service.devices.len(), app.devices.len());
        assert_eq!((service.effect, service.lamps_on), (Effect::Ocean, true));
        // Ein zweites Mal ohne das neue Gerät: es verschwindet auch im Dienst.
        app.remove_device(app.devices.len() - 1);
        take_room(&mut service, Settings::capture(&app, None));
        assert_eq!(service.devices.len(), app.devices.len());
    }

    #[test]
    fn switched_off_devices_stay_off_when_the_app_sends_its_room() {
        let app = scene();
        let mut service = scene();
        take_room(&mut service, Settings::capture(&app, None));
        assert!(enable(&mut service, "Maus", false));
        assert!(!enable(&mut service, "Toaster", false));
        take_room(&mut service, Settings::capture(&app, None));
        let mut preview = scene();
        Report::capture(&service).show_in(&mut preview);
        assert!(!preview.devices[1].enabled);
    }

    #[test]
    fn state_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("rgb-canvas-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut first = scene();
        let mut store = Store::open(&dir, &mut first);
        first.lamps_on = true;
        first.effect = Effect::Aurora;
        store.save(&Mutex::new(first));
        let mut second = scene();
        Store::open(&dir, &mut second);
        assert_eq!((second.effect, second.lamps_on), (Effect::Aurora, true));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
