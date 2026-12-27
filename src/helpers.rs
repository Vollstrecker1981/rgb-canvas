//! Vier Helfer in Home Assistant (Schalter, Effekt, Helligkeit, Tempo), damit
//! Automationen, Dashboards und Sprachbefehle den Dienst bedienen können.
//! Der Dienst legt sie selbst an und hält sie in beide Richtungen gleich.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config;
use crate::control::Command;
use crate::effects::Effect;
use crate::engine::Scene;
use crate::ha::{Client, Error};
use crate::service;

/// Blick auf Änderungen in der Szene.
const TICK: Duration = Duration::from_millis(300);
/// So lange wird auf die Bestätigung eines Werts gewartet.
const ECHO: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Lamps,
    Effect,
    Brightness,
    Speed,
}

impl Field {
    pub const ALL: [Field; 4] = [Field::Lamps, Field::Effect, Field::Brightness, Field::Speed];

    fn domain(self) -> &'static str {
        match self {
            Field::Lamps => "input_boolean",
            Field::Effect => "input_select",
            Field::Brightness | Field::Speed => "input_number",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Field::Lamps => "rgb-canvas Lampen",
            Field::Effect => "rgb-canvas Effekt",
            Field::Brightness => "rgb-canvas Helligkeit",
            Field::Speed => "rgb-canvas Tempo",
        }
    }

    /// Angaben zum Anlegen.
    fn definition(self) -> Value {
        let mut data = match self {
            Field::Lamps => json!({"icon": "mdi:led-strip-variant"}),
            Field::Effect => json!({
                "icon": "mdi:palette",
                "options": Effect::ALL.map(Effect::name),
            }),
            Field::Brightness => json!({
                "icon": "mdi:brightness-6", "min": 0, "max": 100, "step": 1,
                "mode": "slider", "unit_of_measurement": "%",
            }),
            Field::Speed => json!({
                "icon": "mdi:speedometer", "min": 10, "max": 300, "step": 10,
                "mode": "slider", "unit_of_measurement": "%",
            }),
        };
        data["name"] = json!(self.name());
        data["type"] = json!(format!("{}/create", self.domain()));
        data
    }

    /// Der Stand der Szene, so wie der Helfer ihn zeigt.
    fn value(self, scene: &Scene) -> String {
        match self {
            Field::Lamps => if scene.lamps_on { "on" } else { "off" }.into(),
            Field::Effect => scene.effect.name().into(),
            Field::Brightness => ((scene.brightness * 100.0).round() as u32).to_string(),
            Field::Speed => ((scene.speed * 10.0).round() as u32 * 10).to_string(),
        }
    }

    /// Befehl zu einem Zustand aus Home Assistant; "unavailable" u. ä. gibt nichts.
    fn command(self, state: &str) -> Option<Command> {
        let number = || state.parse::<f32>().ok().filter(|v| v.is_finite());
        match self {
            Field::Lamps => match state {
                "on" => Some(Command::SetLampControl(true)),
                "off" => Some(Command::SetLampControl(false)),
                _ => None,
            },
            Field::Effect => Effect::ALL
                .into_iter()
                .find(|e| e.name() == state)
                .map(Command::SetEffect),
            Field::Brightness => number().map(|v| Command::SetBrightness(v / 100.0)),
            Field::Speed => number().map(|v| Command::SetSpeed(v / 100.0)),
        }
    }

    /// Dienstaufruf, der den Helfer auf `value` stellt.
    fn call(self, value: &str) -> (&'static str, Value) {
        match self {
            Field::Lamps if value == "on" => ("turn_on", json!({})),
            Field::Lamps => ("turn_off", json!({})),
            Field::Effect => ("select_option", json!({"option": value})),
            Field::Brightness | Field::Speed => (
                "set_value",
                json!({"value": value.parse::<u32>().unwrap_or(0)}),
            ),
        }
    }
}

/// Was beide Seiten zuletzt wussten, für einen Helfer.
#[derive(Default)]
pub struct Sync {
    known: String,
    sent: Option<Instant>,
}

impl Sync {
    /// Zustand aus Home Assistant. Eigene Bestätigungen ändern nichts.
    pub fn from_home(&mut self, field: Field, state: &str, scene: &mut Scene) {
        let Some(command) = field.command(state) else {
            return;
        };
        // "55.0" und "55" sind derselbe Wert.
        let plain = state.strip_suffix(".0").unwrap_or(state);
        self.sent = None;
        if plain != self.known {
            service::command(scene, command);
            self.known = field.value(scene);
        }
    }

    /// Was nach Home Assistant muss, weil Webseite oder App etwas geändert haben.
    pub fn to_home(&mut self, field: Field, scene: &Scene, now: Instant) -> Option<String> {
        if self.sent.is_some_and(|at| now.duration_since(at) < ECHO) {
            return None;
        }
        let value = field.value(scene);
        if value == self.known {
            return None;
        }
        self.known.clone_from(&value);
        self.sent = Some(now);
        Some(value)
    }
}

/// Den Helfer finden oder anlegen und seine Entity nennen.
fn ensure(
    client: &mut Client,
    field: Field,
    ids: &mut BTreeMap<String, String>,
) -> Result<String, Error> {
    let domain = field.domain();
    let list = client.ask(json!({"type": format!("{domain}/list")}))?;
    let items = list.as_array().cloned().unwrap_or_default();
    let stored = ids.get(field.name()).cloned();
    let found = items
        .iter()
        .find(|i| stored.is_some() && i["id"].as_str() == stored.as_deref())
        .or_else(|| items.iter().find(|i| i["name"] == field.name()));
    let item = match found {
        Some(item) => item.clone(),
        None => client.ask(field.definition())?,
    };
    let Some(id) = item["id"].as_str() else {
        return Err(Error::Failed(format!("{} nicht anlegbar.", field.name())));
    };
    ids.insert(field.name().into(), id.into());
    // Die Entity kann einen Moment nach dem Anlegen erscheinen.
    for _ in 0..20 {
        let entries = client.ask(json!({"type": "config/entity_registry/list"}))?;
        let entity = entries
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| e["platform"] == domain && e["unique_id"] == id)
            .and_then(|e| e["entity_id"].as_str());
        if let Some(entity) = entity {
            return Ok(entity.into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(Error::Failed(format!("{} hat keine Entity.", field.name())))
}

fn run(url: &str, token: &str, scene: &Weak<Mutex<Scene>>, store: &Path) -> Result<(), Error> {
    let mut client = Client::connect(url, token)?;
    let mut ids: BTreeMap<String, String> = config::load_private(store).unwrap_or_default();
    let mut entities = Vec::new();
    for field in Field::ALL {
        entities.push(ensure(&mut client, field, &mut ids)?);
    }
    if let Err(error) = config::save_private(store, &ids) {
        eprintln!("Helfer nicht gemerkt: {error}");
    }
    let states = client.ask(json!({"type": "get_states"}))?;
    let mut sync: [Sync; 4] = Default::default();
    for (sync, entity) in sync.iter_mut().zip(&entities) {
        let state = states
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["entity_id"] == entity.as_str())
            .and_then(|s| s["state"].as_str())
            .unwrap_or_default();
        sync.known = state.strip_suffix(".0").unwrap_or(state).into();
    }
    client.ask(json!({
        "type": "subscribe_trigger",
        "trigger": {"platform": "state", "entity_id": entities},
    }))?;
    loop {
        let event = client.event(TICK)?;
        let Some(scene) = scene.upgrade() else {
            return Ok(());
        };
        let mut calls = Vec::new();
        {
            let mut scene = scene.lock().expect("Scene-Lock");
            if let Some(event) = &event {
                let changed = &event["event"]["variables"]["trigger"]["to_state"];
                let position = entities
                    .iter()
                    .position(|e| changed["entity_id"] == e.as_str());
                if let (Some(i), Some(state)) = (position, changed["state"].as_str()) {
                    sync[i].from_home(Field::ALL[i], state, &mut scene);
                }
            }
            let now = Instant::now();
            for (i, field) in Field::ALL.into_iter().enumerate() {
                if let Some(value) = sync[i].to_home(field, &scene, now) {
                    calls.push((i, value));
                }
            }
        }
        for (i, value) in calls {
            let field = Field::ALL[i];
            let (service, data) = field.call(&value);
            client.call(field.domain(), service, &entities[i], data)?;
        }
    }
}

/// Im eigenen Thread abgleichen, nach Abbrüchen erneut.
pub fn start(url: String, token: String, scene: &Arc<Mutex<Scene>>, folder: PathBuf) {
    let scene = Arc::downgrade(scene);
    let store = folder.join("helfer.json");
    std::thread::spawn(move || {
        while let Err(error) = run(&url, &token, &scene, &store) {
            eprintln!("Helfer in Home Assistant: {error}");
            std::thread::sleep(RETRY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, FakeBackend};

    #[test]
    fn changes_go_both_ways_without_echoing() {
        let mut scene = Scene::new(FakeBackend.devices());
        let mut sync = Sync {
            known: "100".into(),
            sent: None,
        };
        let field = Field::Brightness;
        let start = Instant::now();
        assert_eq!(sync.to_home(field, &scene, start), None);
        // Schieberegler: erst 40, dann gleich 50.
        scene.brightness = 0.4;
        assert_eq!(sync.to_home(field, &scene, start), Some("40".into()));
        scene.brightness = 0.5;
        assert_eq!(sync.to_home(field, &scene, start), None);
        sync.from_home(field, "40.0", &mut scene);
        assert_eq!(scene.brightness, 0.5);
        assert_eq!(sync.to_home(field, &scene, start), Some("50".into()));
        sync.from_home(field, "50.0", &mut scene);
        // Änderung in Home Assistant.
        sync.from_home(field, "20.0", &mut scene);
        assert_eq!(scene.brightness, 0.2);
        assert_eq!(sync.to_home(field, &scene, start), None);
    }

    #[test]
    fn unknown_states_are_ignored() {
        let mut scene = Scene::new(FakeBackend.devices());
        for field in Field::ALL {
            Sync::default().from_home(field, "unavailable", &mut scene);
        }
        assert_eq!((scene.brightness, scene.lamps_on), (1.0, false));
    }
}
