//! `rgb-canvas pc`: läuft ohne Fenster und bringt die Farben auf die PC-Geräte.
//! Als einziger schreibt dieser Teil an OpenRGB; die App liefert nur den Raum und
//! den Schalter über Dateien, ein gekoppelter Dienst den Lichtzustand.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::backend::{Backend, FakeBackend};
use crate::config::{self, Pairing, Settings};
use crate::effects::Rgb;
use crate::engine::Scene;
use crate::lamps::Pace;
use crate::openrgb::{self, Before, Client, Controller, Found};
use crate::remote::Api;
use crate::service;

const FRAME: Duration = Duration::from_millis(33);
const LOOK: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(3);
/// So bald wird eine neue Farbe noch einmal geschickt: manche Geräte (z. B.
/// Logitech G203) übernehmen nur jeden zweiten Befehl.
const REPEAT: Duration = Duration::from_millis(150);
/// Auch Unverändertes ab und zu auffrischen, falls etwas verloren ging.
const REFRESH: Duration = Duration::from_secs(2);

/// Schalter und Wünsche der App an den Hintergrunddienst.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Control {
    /// Ohne gekoppelten Dienst: PC-Geräte steuern.
    pub on: bool,
    /// Dieses Gerät blinken lassen, sobald sich die Nummer ändert.
    #[serde(default)]
    pub blink: String,
    #[serde(default)]
    pub blink_count: u64,
}

/// Was der Hintergrunddienst der App berichtet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub pid: u32,
    pub version: String,
    pub connected: bool,
    pub message: String,
    pub found: Vec<Found>,
}

pub fn control_path(settings: &Path) -> PathBuf {
    settings.with_file_name("pc.json")
}

fn status_path(settings: &Path) -> PathBuf {
    settings.with_file_name("pc-status.json")
}

fn lock(settings: &Path) -> Option<File> {
    let path = settings.with_file_name("pc.lock");
    std::fs::create_dir_all(path.parent()?).ok()?;
    let file = File::options().create(true).append(true).open(path).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

/// Stand des laufenden Hintergrunddienstes, `None` wenn keiner läuft.
pub fn running(settings: &Path) -> Option<Status> {
    if lock(settings).is_some() {
        return None;
    }
    Some(config::load_private(&status_path(settings)).unwrap_or_default())
}

/// Ein Gerät, das gerade von uns gesteuert wird.
struct Taken {
    before: Option<Before>,
    sent: Vec<Rgb>,
    at: Instant,
    /// Die zuletzt geschickte Farbe wurde schon wiederholt.
    repeated: bool,
}

/// Was ein Gerät zeigen soll und wie oft höchstens etwas Neues.
#[derive(Debug)]
struct Want {
    colors: Vec<Rgb>,
    every: Duration,
}

fn every(pace: Pace) -> Duration {
    Duration::from_millis(match pace {
        // Jedes Bild.
        Pace::Fast => 0,
        Pace::Normal => 100,
        Pace::Slow => 250,
    })
}

/// Ob jetzt gesendet werden soll: Neues nach der Pause des Geräts, Gleiches
/// einmal zur Bestätigung und dann nur noch selten. Nach einem neuen Übernehmen
/// (`sent` leer) sofort.
/// Ohne `again` (Geräte mit nur einer Farbe, die zuverlässig ankommt) nur Neues.
fn due(taken: &Taken, want: &Want, now: Instant, again: bool) -> bool {
    let pause = if taken.sent != want.colors {
        want.every
    } else if !again {
        return taken.sent.is_empty();
    } else if taken.repeated {
        REFRESH
    } else {
        want.every.max(REPEAT)
    };
    taken.sent.is_empty() || now - taken.at >= pause
}

/// Die eigene Effektzeit sanft an die des Dienstes angleichen. Kleine
/// Unterschiede kommen von der Laufzeit der Antwort und würden sonst zucken.
fn steady(own: f32, theirs: f32) -> f32 {
    let off = theirs - own;
    if off.abs() > 0.5 {
        theirs
    } else {
        own + off * 0.1
    }
}

/// Die Verbindung zu OpenRGB und was wir dort verändert haben.
struct Link {
    address: String,
    client: Option<Client>,
    controllers: Vec<Controller>,
    /// Nach Gerätekennung; überlebt neue Verbindungen, damit der alte Zustand bleibt.
    taken: BTreeMap<String, Taken>,
    message: String,
    retry: Instant,
}

impl Link {
    fn new(address: &str) -> Link {
        Link {
            address: address.into(),
            client: None,
            controllers: Vec::new(),
            taken: BTreeMap::new(),
            message: String::new(),
            retry: Instant::now(),
        }
    }

    /// Verbinden bzw. die Geräteliste erneuern, dann die Farben angleichen.
    /// `wanted` nennt je Gerätekennung die Farben, die es zeigen soll.
    fn show(&mut self, wanted: &BTreeMap<String, Want>) {
        if self.client.is_none() {
            if Instant::now() < self.retry {
                return;
            }
            self.retry = Instant::now() + RETRY;
        }
        if let Err(error) = self.try_show(wanted) {
            self.client = None;
            self.controllers.clear();
            // Nach einem Neustart von OpenRGB neu übernehmen, den alten Zustand behalten.
            self.taken.values_mut().for_each(|t| t.sent.clear());
            self.message = format!("Der OpenRGB-Server ist nicht erreichbar. ({error})");
        }
    }

    fn try_show(&mut self, wanted: &BTreeMap<String, Want>) -> std::io::Result<()> {
        let fresh = match &mut self.client {
            Some(client) => client.changed()?,
            None => {
                self.client = Some(Client::connect(&self.address)?);
                true
            }
        };
        let client = self.client.as_mut().expect("verbunden");
        if fresh {
            self.controllers = client.controllers()?;
            self.taken.values_mut().for_each(|t| t.sent.clear());
        }
        self.message.clear();
        for (index, controller) in self.controllers.iter().enumerate() {
            let index = index as u32;
            let id = &controller.found.id;
            let Some(want) = wanted.get(id) else {
                if let Some(Taken {
                    before: Some(before),
                    ..
                }) = self.taken.remove(id)
                {
                    client.restore(index, &before)?;
                }
                continue;
            };
            let taken = self.taken.entry(id.clone()).or_insert_with(|| Taken {
                before: controller.before.clone(),
                sent: Vec::new(),
                at: Instant::now(),
                repeated: false,
            });
            let now = Instant::now();
            let Some(still) = &controller.still else {
                if !due(taken, want, now, true) {
                    continue;
                }
                if taken.sent.is_empty() {
                    client.take_over(index)?;
                }
                client.set_colors(index, &want.colors)?;
                taken.repeated = taken.sent == want.colors;
                taken.sent = want.colors.clone();
                taken.at = now;
                continue;
            };
            // Eine Farbe für alles: die aus der Mitte.
            let Some(&middle) = want.colors.get(want.colors.len() / 2) else {
                continue;
            };
            let one = Want {
                colors: vec![middle],
                every: want.every,
            };
            if due(taken, &one, now, false) {
                client.set_still(index, still, middle)?;
                taken.sent = one.colors;
                taken.at = now;
            }
        }
        Ok(())
    }

    fn found(&self) -> Vec<Found> {
        self.controllers.iter().map(|c| c.found.clone()).collect()
    }
}

/// Die Farben für alle verbundenen Geräte; leer, solange nicht gesteuert wird.
fn wanted(scene: &Scene) -> BTreeMap<String, Want> {
    if !scene.lamps_on {
        return BTreeMap::new();
    }
    scene
        .devices
        .iter()
        .zip(&scene.frame)
        .filter_map(|(d, colors)| {
            let want = Want {
                colors: colors.clone(),
                every: every(d.pc_pace()),
            };
            Some((d.pc.as_ref()?.id.clone(), want))
        })
        .collect()
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Liest Raum und Schalter, wenn sich die Dateien ändern.
struct Files {
    settings: PathBuf,
    seen: (Option<SystemTime>, Option<SystemTime>),
    blinked: u64,
}

impl Files {
    fn read(&mut self, scene: &mut Scene, paired: bool) {
        let control_file = control_path(&self.settings);
        let now = (modified(&self.settings), modified(&control_file));
        if now == self.seen {
            return;
        }
        let room_changed = now.0 != self.seen.0;
        self.seen = now;
        if room_changed {
            if let Some(saved) = config::load(&self.settings) {
                take(scene, saved, paired);
            }
        }
        let control: Control = config::load_private(&control_file).unwrap_or_default();
        if !paired {
            scene.lamps_on = control.on;
        }
        if control.blink_count != self.blinked {
            self.blinked = control.blink_count;
            if let Some(i) = scene
                .devices
                .iter()
                .position(|d| d.info.name == control.blink)
            {
                scene.identify(i);
            }
        }
    }
}

/// Den gespeicherten Raum übernehmen. Bei Kopplung bleibt der Lichtzustand beim Dienst.
fn take(scene: &mut Scene, saved: Settings, paired: bool) {
    if paired {
        service::take_room(scene, saved);
    } else {
        let mut fresh = Scene::new(FakeBackend.devices());
        saved.apply(&mut fresh);
        fresh.phase = scene.phase;
        fresh.clock = scene.clock;
        fresh.lamps_on = scene.lamps_on;
        *scene = fresh;
    }
}

/// Fragt den gekoppelten Dienst in einem eigenen Thread, damit die Farben flüssig bleiben.
fn follow(settings: PathBuf, scene: Arc<Mutex<Scene>>, paired: Arc<AtomicBool>) {
    std::thread::spawn(move || loop {
        let pairing = config::load_private::<Pairing>(&config::pairing_path(&settings));
        paired.store(pairing.is_some(), Ordering::SeqCst);
        if let Some(report) = pairing.and_then(|p| Api::new(p).report().ok()) {
            let mut scene = scene.lock().expect("Scene-Lock");
            let own = scene.phase;
            report.show_in(&mut scene);
            scene.phase = steady(own, scene.phase);
        }
        std::thread::sleep(LOOK);
    });
}

/// Läuft, bis ein Signal kommt, und stellt dann den alten Zustand wieder her.
pub fn run(settings: &Path) -> std::io::Result<()> {
    let Some(_lock) = lock(settings) else {
        eprintln!("Der Hintergrunddienst läuft schon.");
        return Ok(());
    };
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    let scene = Arc::new(Mutex::new(Scene::new(FakeBackend.devices())));
    let paired = Arc::new(AtomicBool::new(
        config::load_private::<Pairing>(&config::pairing_path(settings)).is_some(),
    ));
    follow(settings.into(), scene.clone(), paired.clone());

    let address = std::env::var("RGB_OPENRGB").unwrap_or_else(|_| openrgb::ADDRESS.into());
    let mut link = Link::new(&address);
    let mut files = Files {
        settings: settings.into(),
        seen: (None, None),
        blinked: config::load_private::<Control>(&control_path(settings))
            .map_or(0, |c| c.blink_count),
    };
    let mut reported = Status::default();
    let mut look = Instant::now();
    let mut last = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let colors = {
            let mut scene = scene.lock().expect("Scene-Lock");
            if now >= look {
                look = now + LOOK;
                files.read(&mut scene, paired.load(Ordering::SeqCst));
            }
            scene.advance((now - last).as_secs_f32());
            wanted(&scene)
        };
        last = now;
        link.show(&colors);
        let status = Status {
            pid: std::process::id(),
            version: env!("RGB_CANVAS_VERSION").into(),
            connected: link.client.is_some(),
            message: link.message.clone(),
            found: link.found(),
        };
        if status != reported {
            config::save_private(&status_path(settings), &status)?;
            reported = status;
        }
        std::thread::sleep(FRAME.saturating_sub(now.elapsed()));
    }
    link.retry = Instant::now();
    link.show(&BTreeMap::new());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_devices_wait_and_every_colour_is_sent_twice() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let want = Want {
            colors: vec![Rgb(1, 2, 3)],
            every: every(Pace::Normal),
        };
        let mut taken = Taken {
            before: None,
            sent: Vec::new(),
            at: start,
            repeated: false,
        };
        assert!(due(&taken, &want, start, true));
        taken.sent = vec![Rgb(9, 9, 9)];
        assert!(!due(&taken, &want, after(60), true));
        assert!(due(&taken, &want, after(100), true));
        taken.sent = want.colors.clone();
        assert!(!due(&taken, &want, after(100), true));
        assert!(due(&taken, &want, after(150), true));
        taken.repeated = true;
        assert!(!due(&taken, &want, after(1000), true));
        assert!(due(&taken, &want, after(2000), true));
    }

    #[test]
    fn the_mouse_gets_one_colour_through_its_mode_and_is_restored() {
        let (address, packets) = crate::openrgb::tests::server();
        let mut link = Link::new(&address);
        let want = |colors: &[Rgb]| {
            let want = Want {
                colors: colors.to_vec(),
                every: Duration::ZERO,
            };
            BTreeMap::from([("Logitech G203 Lightsync".to_string(), want)])
        };
        let next = || packets.recv_timeout(Duration::from_secs(2)).unwrap();
        let (red, green, blue) = (Rgb(9, 0, 0), Rgb(0, 9, 0), Rgb(0, 0, 9));
        for colors in [[red, green, blue], [red, green, blue], [red, blue, red]] {
            link.show(&want(&colors));
        }
        link.show(&BTreeMap::new());
        // Zweimal dieselbe Farbe geht nur einmal hinaus, ohne SETCUSTOMMODE.
        for color in [[0, 9, 0, 0], [0, 0, 9, 0]] {
            let (packet, data) = next();
            assert_eq!((packet, &data[4..8]), (1101, &[1, 0, 0, 0][..]));
            assert_eq!(&data[data.len() - 4..], color);
        }
        // Zurück in den Modus von vorher, mit den alten Farben.
        let (packet, data) = next();
        assert_eq!((packet, &data[4..8]), (1101, &[0, 0, 0, 0][..]));
        assert_eq!(next().0, 1050);
    }

    #[test]
    fn small_time_differences_are_eased_large_ones_jump() {
        assert!((steady(10.0, 10.1) - 10.01).abs() < 1e-4);
        assert_eq!(steady(10.0, 30.0), 30.0);
    }
}
