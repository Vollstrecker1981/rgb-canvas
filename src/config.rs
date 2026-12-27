//! Speichert Standorte und Lichteinstellungen zwischen zwei Starts.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::backend::DeviceInfo;
use crate::control::Command;
use crate::effects::{Effect, Rgb};
use crate::engine::Scene;
use crate::lamps::{Link, Pace};
use crate::layout::{Furniture, Kind, Placement, Room};
use crate::openrgb::Found;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceSettings {
    pub position: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
    pub enabled: bool,
    /// Nur bei selbst angelegten Geräten: Art und LED-Zahl zum Wiederherstellen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<(Kind, usize)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lamp: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<Found>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc_pace: Option<Pace>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub effect: Effect,
    pub color: Rgb,
    pub speed: f32,
    pub brightness: f32,
    pub power: bool,
    /// Nach Gerätename. Geräte, die gerade fehlen, behalten ihren Eintrag.
    pub devices: BTreeMap<String, DeviceSettings>,
    #[serde(default)]
    pub removed: BTreeSet<String>,
    /// Fehlt in Dateien der ersten Testversion: dann bleibt das Beispielzimmer.
    #[serde(default)]
    pub furniture: Option<Vec<Furniture>>,
    #[serde(default)]
    pub room: Option<Room>,
}

impl Settings {
    /// Den Zustand der Szene aufnehmen; `previous` liefert die Einträge
    /// von Geräten, die gerade nicht da sind.
    pub fn capture(scene: &Scene, previous: Option<&Settings>) -> Settings {
        let mut devices = previous.map(|s| s.devices.clone()).unwrap_or_default();
        devices.retain(|name, saved| saved.added.is_none() && !scene.removed.contains(name));
        for device in &scene.devices {
            let p = device.placement;
            devices.insert(
                device.info.name.clone(),
                DeviceSettings {
                    position: p.position,
                    yaw: p.yaw,
                    scale: p.scale,
                    enabled: device.enabled,
                    added: device
                        .info
                        .added
                        .then(|| (device.info.kind, scene.led_count_of(device))),
                    lamp: device.lamp.clone(),
                    pc: device.pc.clone(),
                    pc_pace: device.pc_pace,
                },
            );
        }
        Settings {
            effect: scene.effect,
            color: scene.color,
            speed: scene.speed,
            brightness: scene.brightness,
            power: scene.power,
            devices,
            removed: scene.removed.clone(),
            furniture: Some(scene.furniture.clone()),
            room: Some(scene.room.clone()),
        }
    }

    /// Gespeichertes auf die Szene übertragen. Werte aus der Datei werden begrenzt.
    pub fn apply(&self, scene: &mut Scene) {
        scene.apply(Command::SetEffect(self.effect));
        scene.apply(Command::SetColor(self.color));
        scene.apply(Command::SetSpeed(self.speed));
        scene.apply(Command::SetBrightness(self.brightness));
        scene.apply(Command::SetPower(self.power));
        if let Some(room) = self.room.as_ref().filter(|r| r.is_valid()) {
            scene.room = room.clone();
        }
        let room = scene.room.clone();
        if let Some(furniture) = &self.furniture {
            scene.furniture = furniture.clone();
            scene.furniture.iter_mut().for_each(|f| f.limit(&room));
        }
        scene.removed = self.removed.clone();
        scene
            .devices
            .retain(|d| !self.removed.contains(&d.info.name));
        for (name, saved) in &self.devices {
            let Some((kind, leds)) = saved.added else {
                continue;
            };
            if !scene.devices.iter().any(|d| &d.info.name == name) {
                scene.add_device(DeviceInfo {
                    name: name.clone(),
                    kind,
                    leds: leds.clamp(1, 1000),
                    placement: Placement::new(saved.position, saved.yaw),
                    added: true,
                });
            }
        }
        for device in &mut scene.devices {
            let Some(saved) = self.devices.get(&device.info.name) else {
                continue;
            };
            let mut placement = Placement::new(saved.position, saved.yaw.clamp(0.0, 360.0));
            placement.scale = saved.scale.clamp(0.4, 2.5);
            placement.move_by([0.0; 3], &room);
            device.placement = placement;
            device.enabled = saved.enabled;
            device.lamp = saved.lamp.clone();
            if let Some(found) = &saved.pc {
                device.connect_pc(found);
            }
            device.pc_pace = saved.pc_pace;
        }
        scene.advance(0.0);
    }
}

/// `$XDG_CONFIG_HOME/rgb-canvas/config.json`, sonst unter `~/.config`.
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("rgb-canvas").join("config.json"))
}

/// Liest die Datei. Fehlt sie oder ist sie unlesbar, gelten die Startwerte;
/// eine kaputte Datei wird als `.bak` aufgehoben.
pub fn load(path: &Path) -> Option<Settings> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                eprintln!("Einstellungen nicht lesbar ({}): {error}", path.display());
            }
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(settings) => Some(settings),
        Err(error) => {
            let backup = path.with_extension("json.bak");
            eprintln!(
                "Einstellungen beschädigt, aufgehoben als {}: {error}",
                backup.display()
            );
            if let Err(error) = std::fs::rename(path, backup) {
                eprintln!("Aufheben fehlgeschlagen: {error}");
            }
            None
        }
    }
}

/// Erst in eine zweite Datei schreiben, dann tauschen: so bleibt nie eine halbe Datei.
pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(settings)?)?;
    std::fs::rename(temporary, path)
}

/// Adresse und Zugangsschlüssel für Home Assistant.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Access {
    pub url: String,
    pub token: String,
}

/// Eigene Datei neben den Einstellungen.
pub fn access_path(settings: &Path) -> PathBuf {
    settings.with_file_name("homeassistant.json")
}

pub fn load_access(path: &Path) -> Option<Access> {
    load_private(path)
}

/// Nur für den eigenen Benutzer lesbar: der Schlüssel öffnet das ganze Haus.
pub fn save_access(path: &Path, access: &Access) -> io::Result<()> {
    save_private(path, access)
}

/// Adresse und Kopplungsschlüssel des Dienstes.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Pairing {
    pub url: String,
    pub key: String,
}

pub fn pairing_path(settings: &Path) -> PathBuf {
    settings.with_file_name("dienst.json")
}

pub fn load_private<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// JSON-Datei, die nur der eigene Benutzer lesen kann.
pub fn save_private<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&temporary);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?
        .write_all(serde_json::to_string(value)?.as_bytes())?;
    std::fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, FakeBackend};

    fn scene() -> Scene {
        Scene::new(FakeBackend.devices())
    }

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("rgb-canvas-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn saved_state_comes_back() {
        let dir = folder("roundtrip");
        let path = dir.join("config.json");
        let mut changed = scene();
        changed.effect = Effect::Lava;
        changed.brightness = 0.4;
        changed.devices[5].placement.position = [1.0, 2.0, 0.5];
        changed.devices[5].enabled = false;
        save(&path, &Settings::capture(&changed, None)).unwrap();

        let mut fresh = scene();
        load(&path).unwrap().apply(&mut fresh);
        assert_eq!((fresh.effect, fresh.brightness), (Effect::Lava, 0.4));
        assert_eq!(fresh.devices[5].placement, changed.devices[5].placement);
        assert!(!fresh.devices[5].enabled);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_and_broken_files_give_nothing() {
        let dir = folder("broken");
        let path = dir.join("config.json");
        assert!(load(&path).is_none());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{ halb").unwrap();
        assert!(load(&path).is_none());
        assert_eq!(
            std::fs::read_to_string(dir.join("config.json.bak")).unwrap(),
            "{ halb"
        );
        assert!(!path.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn added_renamed_and_removed_devices_survive() {
        let mut changed = scene();
        let lamp = changed.new_device(Kind::Bulb);
        assert!(changed.rename_device(lamp, "Flurlicht"));
        assert!(!changed.rename_device(lamp, "Maus"));
        assert!(changed.rename_device(0, "Meine Tastatur"));
        changed.remove_device(1); // Maus
        changed.furniture.truncate(2);
        let saved = Settings::capture(&changed, Some(&Settings::capture(&scene(), None)));

        let mut fresh = scene();
        saved.apply(&mut fresh);
        let names = |s: &Scene| {
            let mut n: Vec<_> = s.devices.iter().map(|d| d.info.name.clone()).collect();
            n.sort();
            n
        };
        assert_eq!(names(&fresh), names(&changed));
        assert_eq!(fresh.furniture, changed.furniture);
    }

    #[test]
    fn access_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("access");
        let path = access_path(&dir.join("config.json"));
        let access = Access {
            url: "http://ha.local:8123".into(),
            token: "geheim".into(),
        };
        save_access(&path, &access).unwrap();
        save_access(&path, &access).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(load_access(&path) == Some(access));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn room_is_restored_and_a_broken_one_ignored() {
        let mut changed = scene();
        changed.room = Room::rectangle([1.0, 0.0], 8.0, 3.0, 3.0);
        let mut saved = Settings::capture(&changed, None);
        let mut fresh = scene();
        saved.apply(&mut fresh);
        assert_eq!(fresh.room, changed.room);

        saved.room.as_mut().unwrap().corners.truncate(1);
        let mut fresh = scene();
        saved.apply(&mut fresh);
        assert_eq!(fresh.room, Room::default());
    }

    #[test]
    fn file_of_the_first_test_version_still_loads() {
        let text = r#"{"effect":"Lava","color":[0,170,255],"speed":1.0,"brightness":0.5,
            "power":true,"devices":{"Maus":{"position":[1.0,1.0,1.0],"yaw":0.0,
            "scale":1.0,"enabled":true}}}"#;
        let mut target = scene();
        serde_json::from_str::<Settings>(text)
            .unwrap()
            .apply(&mut target);
        assert_eq!(target.devices[1].placement.position, [1.0, 1.0, 1.0]);
        assert_eq!(target.devices.len(), 10);
        assert_eq!(target.furniture.len(), 10);
    }

    #[test]
    fn missing_devices_are_kept_and_wild_values_limited() {
        let mut saved = Settings::capture(&scene(), None);
        let far = DeviceSettings {
            position: [99.0, -5.0, 0.0],
            yaw: 0.0,
            scale: 50.0,
            enabled: true,
            added: None,
            lamp: None,
            pc: None,
            pc_pace: None,
        };
        saved
            .devices
            .insert("Nicht angeschlossen".into(), far.clone());
        saved.devices.insert("Maus".into(), far);
        let mut target = scene();
        saved.apply(&mut target);
        assert_eq!(target.devices[1].placement.position, [2.5, 0.0, 0.0]);
        assert_eq!(target.devices[1].placement.scale, 2.5);
        let again = Settings::capture(&target, Some(&saved));
        assert!(again.devices.contains_key("Nicht angeschlossen"));
    }
}
