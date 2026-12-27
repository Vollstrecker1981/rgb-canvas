//! Lässt echte Lampen dem Effekt folgen: eigener Thread, gedrosselt, und mit
//! Wiederherstellen des vorherigen Zustands.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::effects::Rgb;
use crate::engine::Scene;
use crate::ha::{Client, Error, Light};

/// Takt des Threads.
const TICK: Duration = Duration::from_millis(20);
/// Höchstens so oft wird insgesamt etwas gesendet.
const GAP: Duration = Duration::from_millis(50);
/// Ohne Antwort gilt ein Befehl nach dieser Zeit als verloren.
/// So oft wird nach Lampen gesucht, die noch fehlen.
const RELIST: Duration = Duration::from_secs(10);
const LOST: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(5);

/// Wie oft eine Lampe neue Farben verträgt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pace {
    Fast,
    Normal,
    Slow,
}

impl Pace {
    pub fn name(self) -> &'static str {
        match self {
            Pace::Fast => "schnell",
            Pace::Normal => "normal",
            Pace::Slow => "träge",
        }
    }

    pub fn next(self) -> Pace {
        match self {
            Pace::Fast => Pace::Normal,
            Pace::Normal => Pace::Slow,
            Pace::Slow => Pace::Fast,
        }
    }

    fn interval(self) -> Duration {
        Duration::from_millis(match self {
            Pace::Fast => 200,
            Pace::Normal => 500,
            Pace::Slow => 1500,
        })
    }

    /// Vorschlag nach der Integration.
    pub fn for_platform(platform: &str) -> Pace {
        match platform {
            "esphome" | "wled" | "yeelight" => Pace::Fast,
            // Funknetze vertragen wenig Verkehr.
            "zha" | "mqtt" | "matter" | "deconz" | "hue" => Pace::Slow,
            _ => Pace::Normal,
        }
    }
}

/// Verbindung eines Geräts im Raum zu einer Lampe in Home Assistant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub entity: String,
    pub pace: Pace,
}

/// Was eine Lampe zeigen soll.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shown {
    Off,
    /// Farbe mit voller Sättigung der Helligkeit, Helligkeit getrennt (1..255).
    On {
        color: Rgb,
        brightness: u8,
    },
}

impl Shown {
    /// Aus der mittleren Farbe der LEDs. Ein dunkler Moment im Effekt schaltet
    /// die Lampe nicht aus, sonst flackert sie.
    pub fn from_colors(colors: &[Rgb]) -> Shown {
        let n = colors.len().max(1) as u32;
        let sum = colors.iter().fold([0u32; 3], |s, c| {
            [s[0] + c.0 as u32, s[1] + c.1 as u32, s[2] + c.2 as u32]
        });
        let [r, g, b] = sum.map(|v| v / n);
        let top = r.max(g).max(b);
        let full = |v: u32| (v * 255).checked_div(top).unwrap_or(255) as u8;
        Shown::On {
            color: Rgb(full(r), full(g), full(b)),
            brightness: top.max(1) as u8,
        }
    }

    /// Ob sich das Senden lohnt.
    pub fn differs(self, other: Shown, colored: bool) -> bool {
        match (self, other) {
            (Shown::Off, Shown::Off) => false,
            (
                Shown::On { color, brightness },
                Shown::On {
                    color: c,
                    brightness: b,
                },
            ) => {
                brightness.abs_diff(b) >= 5
                    || (colored
                        && (color.0.abs_diff(c.0) >= 10
                            || color.1.abs_diff(c.1) >= 10
                            || color.2.abs_diff(c.2) >= 10))
            }
            _ => true,
        }
    }
}

/// Dienst und Daten, die den gemerkten Zustand wieder herstellen.
pub fn restore_call(state: &Value) -> Option<(&'static str, Value)> {
    match state["state"].as_str()? {
        "off" => Some(("turn_off", json!({}))),
        "on" => {
            let attributes = &state["attributes"];
            let mut data = Map::new();
            let mut keep = |key: &str| {
                if !attributes[key].is_null() {
                    data.insert(key.into(), attributes[key].clone());
                }
            };
            keep("brightness");
            match attributes["color_mode"].as_str().unwrap_or_default() {
                "color_temp" => keep("color_temp_kelvin"),
                "hs" => keep("hs_color"),
                "xy" => keep("xy_color"),
                "rgb" => keep("rgb_color"),
                "rgbw" => keep("rgbw_color"),
                "rgbww" => keep("rgbww_color"),
                _ => {}
            }
            // Ein laufender Lampeneffekt hat Vorrang vor der Farbe.
            if let Some(effect) = attributes["effect"].as_str() {
                if !["", "none", "off"].contains(&effect.to_lowercase().as_str()) {
                    data.insert("effect".into(), effect.into());
                }
            }
            Some(("turn_on", Value::Object(data)))
        }
        // Nicht erreichbar: nichts zu merken.
        _ => None,
    }
}

/// Stand der Verbindung für die Oberfläche.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Off,
    Connecting,
    Connected,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub state: State,
    pub lights: Vec<Light>,
    /// Zählt hoch, wenn sich die Lampenliste ändert.
    pub version: u64,
}

enum Order {
    Connect { url: String, token: String },
    Disconnect,
    Reload,
    Stop,
}

/// Griff der Oberfläche auf den Lampen-Thread.
pub struct Lamps {
    orders: Sender<Order>,
    status: Arc<Mutex<Status>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Lamps {
    pub fn start(scene: &Arc<Mutex<Scene>>) -> Lamps {
        let (orders, inbox) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let worker = Worker {
            scene: Arc::downgrade(scene),
            status: status.clone(),
            inbox,
            access: None,
            client: None,
            retry: None,
            lamps: HashMap::new(),
            skipped: HashMap::new(),
            loaded: Instant::now(),
            sent_last: Instant::now(),
        };
        Lamps {
            orders,
            status,
            thread: Some(std::thread::spawn(move || worker.run())),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().expect("Status-Lock").clone()
    }

    pub fn connect(&self, url: &str, token: &str) {
        let _ = self.orders.send(Order::Connect {
            url: url.into(),
            token: token.into(),
        });
    }

    /// Lampen zurückstellen und trennen.
    pub fn disconnect(&self) {
        let _ = self.orders.send(Order::Disconnect);
    }

    pub fn reload(&self) {
        let _ = self.orders.send(Order::Reload);
    }

    /// Beim Beenden: Lampen zurückstellen und auf den Thread warten.
    pub fn stop(&mut self) {
        let _ = self.orders.send(Order::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Eine Lampe, die gerade von uns gesteuert wird.
struct Active {
    /// Zustand von vorher.
    before: Value,
    shown: Option<Shown>,
    sent: Instant,
    /// Unbeantworteter Befehl.
    waiting: Option<u64>,
    /// Nummer des Befehls für den Musikmodus (Yeelight).
    music: Option<u64>,
    /// Musikmodus abgelehnt: dann nur noch selten senden.
    limited: bool,
}

struct Wanted {
    entity: String,
    pace: Pace,
    shown: Shown,
}

/// Welche Lampen gerade was zeigen sollen.
fn wanted(scene: &Scene) -> Vec<Wanted> {
    if scene.remote {
        return Vec::new();
    }
    scene
        .devices
        .iter()
        .enumerate()
        .filter_map(|(i, device)| {
            let link = device.lamp.as_ref()?;
            let shown = match scene.identifying(i) {
                // Zum Wiederfinden: eine Sekunde weiß, eine Sekunde aus.
                Some(since) if since < 1.0 => Shown::from_colors(&[Rgb(255, 255, 255)]),
                Some(_) => Shown::Off,
                None if !scene.lamps_on => return None,
                None if !scene.power || !device.enabled => Shown::Off,
                None => Shown::from_colors(scene.frame.get(i)?),
            };
            Some(Wanted {
                entity: link.entity.clone(),
                pace: link.pace,
                shown,
            })
        })
        .collect()
}

struct Worker {
    scene: Weak<Mutex<Scene>>,
    status: Arc<Mutex<Status>>,
    inbox: Receiver<Order>,
    access: Option<(String, String)>,
    client: Option<Client>,
    /// Wann nach einem Abbruch neu verbunden wird.
    retry: Option<Instant>,
    lamps: HashMap<String, Active>,
    /// Gerade nicht erreichbare Lampen und wann wieder nachgesehen wird.
    skipped: HashMap<String, Instant>,
    /// Wann die Lampenliste zuletzt gelesen wurde.
    loaded: Instant,
    sent_last: Instant,
}

impl Worker {
    fn run(mut self) {
        loop {
            match self.inbox.recv_timeout(TICK) {
                Ok(Order::Connect { url, token }) => {
                    self.release_all();
                    self.access = Some((url, token));
                    self.connect();
                }
                Ok(Order::Disconnect) => {
                    self.release_all();
                    self.client = None;
                    self.access = None;
                    self.retry = None;
                    self.publish(State::Off, Some(Vec::new()));
                }
                Ok(Order::Reload) => {
                    if let Err(error) = self.load() {
                        self.fail(error);
                    }
                }
                Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    self.release_all();
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.retry.is_some_and(|at| Instant::now() >= at) {
                self.connect();
            }
            if let Err(error) = self.step() {
                self.fail(error);
            }
        }
    }

    fn publish(&self, state: State, lights: Option<Vec<Light>>) {
        let mut status = self.status.lock().expect("Status-Lock");
        status.state = state;
        if let Some(lights) = lights {
            status.lights = lights;
        }
        status.version += 1;
    }

    fn connect(&mut self) {
        self.retry = None;
        let Some((url, token)) = self.access.clone() else {
            return;
        };
        self.publish(State::Connecting, None);
        match Client::connect(&url, &token) {
            Ok(client) => {
                self.client = Some(client);
                if let Err(error) = self.load() {
                    self.fail(error);
                }
            }
            Err(error) => self.fail(error),
        }
    }

    fn load(&mut self) -> Result<(), Error> {
        let Some(client) = &mut self.client else {
            return Ok(());
        };
        let lights = client.lights()?;
        self.loaded = Instant::now();
        let same = {
            let status = self.status.lock().expect("Status-Lock");
            status.state == State::Connected && status.lights == lights
        };
        if !same {
            self.publish(State::Connected, Some(lights));
        }
        Ok(())
    }

    /// Verbindung verwerfen. Die gemerkten Zustände bleiben für später.
    fn fail(&mut self, error: Error) {
        self.client = None;
        self.retry = (error != Error::Denied).then(|| Instant::now() + RETRY);
        for lamp in self.lamps.values_mut() {
            lamp.shown = None;
            lamp.waiting = None;
            lamp.music = None;
        }
        self.publish(State::Failed(error.to_string()), None);
    }

    fn info(&self, entity: &str) -> Option<Light> {
        let status = self.status.lock().expect("Status-Lock");
        status.lights.iter().find(|l| l.entity == entity).cloned()
    }

    /// Antworten einsammeln, Lampen übernehmen oder freigeben, höchstens eine senden.
    fn step(&mut self) -> Result<(), Error> {
        let Some(scene) = self.scene.upgrade() else {
            return Ok(());
        };
        let wanted = wanted(&scene.lock().expect("Scene-Lock"));
        let Some(client) = &mut self.client else {
            return Ok(());
        };
        for (id, success) in client.answers()? {
            for lamp in self.lamps.values_mut() {
                if lamp.waiting == Some(id) {
                    lamp.waiting = None;
                }
                if lamp.music == Some(id) {
                    lamp.music = None;
                    lamp.limited = !success;
                }
            }
        }

        let gone: Vec<String> = self
            .lamps
            .keys()
            .filter(|e| !wanted.iter().any(|w| &w.entity == *e))
            .cloned()
            .collect();
        for entity in gone {
            self.release(&entity)?;
        }

        let now = Instant::now();
        self.skipped.retain(|_, again| *again > now);
        if wanted
            .iter()
            .any(|w| !self.lamps.contains_key(&w.entity) && !self.skipped.contains_key(&w.entity))
        {
            self.take(&wanted)?;
        }

        // Direkt nach einem Neustart kennt Home Assistant noch nicht alle Lampen.
        if self.loaded.elapsed() >= RELIST && wanted.iter().any(|w| self.info(&w.entity).is_none())
        {
            self.load()?;
        }

        if self.sent_last.elapsed() < GAP {
            return Ok(());
        }
        // Von den fälligen Lampen die, die am längsten wartet.
        let next = wanted
            .iter()
            .filter_map(|w| {
                let lamp = self.lamps.get(&w.entity)?;
                let light = self.info(&w.entity)?;
                let pace = if lamp.limited { Pace::Slow } else { w.pace };
                let due = lamp.sent.elapsed() >= pace.interval()
                    && (lamp.waiting.is_none() || lamp.sent.elapsed() > LOST)
                    && lamp.shown.is_none_or(|s| w.shown.differs(s, light.color));
                due.then_some((w, light, pace, lamp.sent))
            })
            .min_by_key(|(.., sent)| *sent);
        let Some((w, light, pace, _)) = next else {
            return Ok(());
        };
        let (service, mut data) = match w.shown {
            Shown::Off => ("turn_off", json!({})),
            Shown::On { color, brightness } => {
                let mut data = json!({"brightness": brightness});
                if light.color {
                    data["rgb_color"] = json!([color.0, color.1, color.2]);
                }
                ("turn_on", data)
            }
        };
        if light.transition {
            data["transition"] = json!(pace.interval().as_secs_f32());
        }
        let Some(client) = &mut self.client else {
            return Ok(());
        };
        let id = client.call("light", service, &w.entity, data)?;
        self.sent_last = Instant::now();
        if let Some(lamp) = self.lamps.get_mut(&w.entity) {
            lamp.sent = self.sent_last;
            lamp.waiting = Some(id);
            lamp.shown = Some(w.shown);
        }
        Ok(())
    }

    /// Neue Lampen übernehmen: erst den jetzigen Zustand merken.
    fn take(&mut self, wanted: &[Wanted]) -> Result<(), Error> {
        let Some(client) = &mut self.client else {
            return Ok(());
        };
        let states = client.states()?;
        for w in wanted {
            if self.lamps.contains_key(&w.entity) {
                continue;
            }
            // Ohne bekannten Zustand (nicht erreichbar) wird nicht angefasst.
            let Some(before) = states.get(&w.entity).filter(|s| restore_call(s).is_some()) else {
                self.skipped
                    .insert(w.entity.clone(), Instant::now() + RETRY);
                continue;
            };
            let yeelight = {
                let status = self.status.lock().expect("Status-Lock");
                status
                    .lights
                    .iter()
                    .any(|l| l.entity == w.entity && l.platform == "yeelight")
            };
            // Ohne Musikmodus sperren Yeelights nach 60 Befehlen pro Minute.
            let music = match self.client.as_mut() {
                Some(client) if yeelight => Some(client.call(
                    "yeelight",
                    "set_music_mode",
                    &w.entity,
                    json!({"music_mode": true}),
                )?),
                _ => None,
            };
            self.lamps.insert(
                w.entity.clone(),
                Active {
                    before: before.clone(),
                    shown: None,
                    sent: Instant::now() - Duration::from_secs(60),
                    waiting: None,
                    music,
                    limited: yeelight,
                },
            );
        }
        Ok(())
    }

    /// Eine Lampe in ihren vorherigen Zustand zurückversetzen.
    fn release(&mut self, entity: &str) -> Result<(), Error> {
        let Some(client) = &mut self.client else {
            return Ok(());
        };
        let Some(lamp) = self.lamps.get(entity) else {
            return Ok(());
        };
        let was_off = lamp.before["state"] == "off";
        if let Some((service, data)) = restore_call(&lamp.before) {
            client.call("light", service, entity, data)?;
        }
        let yeelight = self.info(entity).is_some_and(|l| l.platform == "yeelight");
        if let Some(client) = self.client.as_mut().filter(|_| yeelight && was_off) {
            client.call(
                "yeelight",
                "set_music_mode",
                entity,
                json!({"music_mode": false}),
            )?;
        }
        self.lamps.remove(entity);
        Ok(())
    }

    /// Alle zurückstellen und auf die Bestätigungen warten.
    fn release_all(&mut self) {
        if self.client.is_none() && !self.lamps.is_empty() && self.access.is_some() {
            // Nach einem Abbruch noch ein Versuch, damit nichts verstellt bleibt.
            self.connect();
        }
        let entities: Vec<String> = self.lamps.keys().cloned().collect();
        if entities.is_empty() {
            return;
        }
        for entity in entities {
            if let Err(error) = self.release(&entity) {
                eprintln!("Lampe {entity} nicht zurückgestellt: {error}");
            }
        }
        // Eine harmlose Frage: ihre Antwort kommt nach den Befehlen davor.
        if let Some(client) = &mut self.client {
            let _ = client.ask(json!({"type": "get_config"}));
        }
        self.lamps.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, FakeBackend};

    #[test]
    fn colour_and_brightness_are_split_and_dark_stays_on() {
        let half_red = Shown::from_colors(&[Rgb(100, 0, 0), Rgb(100, 100, 0)]);
        assert_eq!(
            half_red,
            Shown::On {
                color: Rgb(255, 127, 0),
                brightness: 100
            }
        );
        assert!(matches!(
            Shown::from_colors(&[Rgb::default()]),
            Shown::On { brightness: 1, .. }
        ));
    }

    #[test]
    fn small_changes_are_not_sent() {
        let on = |r, brightness| Shown::On {
            color: Rgb(r, 0, 0),
            brightness,
        };
        assert!(!on(255, 100).differs(on(250, 102), true));
        assert!(on(255, 100).differs(on(200, 100), true));
        assert!(!on(255, 100).differs(on(200, 100), false));
        assert!(on(255, 100).differs(Shown::Off, false));
    }

    #[test]
    fn previous_state_is_rebuilt() {
        assert_eq!(
            restore_call(&json!({"state": "off"})),
            Some(("turn_off", json!({})))
        );
        let warm = json!({"state": "on", "attributes": {
            "brightness": 120, "color_mode": "color_temp", "color_temp_kelvin": 2700,
            "rgb_color": [255, 167, 87], "effect": "Off"}});
        assert_eq!(
            restore_call(&warm),
            Some((
                "turn_on",
                json!({"brightness": 120, "color_temp_kelvin": 2700})
            ))
        );
        assert_eq!(restore_call(&json!({"state": "unavailable"})), None);
    }

    #[test]
    fn lamps_are_touched_only_when_linked_and_switched_on() {
        let mut scene = Scene::new(FakeBackend.devices());
        assert!(wanted(&scene).is_empty());
        scene.devices[5].lamp = Some(Link {
            entity: "light.sofa".into(),
            pace: Pace::Fast,
        });
        assert!(wanted(&scene).is_empty());
        scene.identify(5);
        assert_eq!(wanted(&scene).len(), 1);
        scene.advance(3.0);
        assert!(wanted(&scene).is_empty());
        scene.lamps_on = true;
        scene.power = false;
        assert_eq!(wanted(&scene)[0].shown, Shown::Off);
    }
}
