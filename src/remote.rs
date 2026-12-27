//! Die PC-App mit dem Dienst koppeln: Raum übertragen, Befehle weiterreichen und
//! den Lichtzustand des Dienstes in der Vorschau zeigen.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::json;

use crate::config::{Pairing, Settings};
use crate::control::Command;
use crate::effects::{Effect, Rgb};
use crate::engine::Scene;
use crate::lamps::State;
use crate::service::Report;

const TICK: Duration = Duration::from_millis(500);
const ANSWER: Duration = Duration::from_secs(4);
const PORT: u16 = 8765;

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub state: State,
    pub report: Report,
}

enum Order {
    Pair(Pairing),
    Unpair,
    Send(Command),
    Identify(String),
    Enable(String, bool),
    Stop,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(ANSWER))
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into()
}

/// Die Schnittstelle eines gekoppelten Dienstes.
pub struct Api {
    agent: ureq::Agent,
    pairing: Pairing,
}

impl Api {
    pub fn new(pairing: Pairing) -> Api {
        Api {
            agent: agent(),
            pairing,
        }
    }

    fn request(&self, method: &str, path: &str, body: Option<String>) -> Result<String, String> {
        let url = format!("{}{path}", base_url(&self.pairing.url));
        let key = format!("Bearer {}", self.pairing.key.trim());
        let sent = match body {
            None => self.agent.get(&url).header("Authorization", &key).call(),
            Some(body) => if method == "PUT" {
                self.agent.put(&url)
            } else {
                self.agent.post(&url)
            }
            .header("Authorization", &key)
            .header("Content-Type", "application/json")
            .send(body),
        };
        let mut response = sent.map_err(|e| format!("Der Dienst ist nicht erreichbar. ({e})"))?;
        match response.status().as_u16() {
            200 => response
                .body_mut()
                .read_to_string()
                .map_err(|e| format!("Antwort unlesbar. ({e})")),
            401 => Err("Der Kopplungsschlüssel stimmt nicht.".into()),
            // Ein Gerät, das der Dienst noch nicht kennt, ist kein Fehler.
            404 if path == "/api/identify" || path == "/api/enable" => Ok(String::new()),
            code => Err(format!("Der Dienst antwortet mit Fehler {code}.")),
        }
    }

    pub fn report(&self) -> Result<Report, String> {
        let text = self.request("GET", "/api/state", None)?;
        serde_json::from_str(&text)
            .map_err(|_| "Unter dieser Adresse läuft nicht der rgb-canvas-Dienst.".into())
    }

    pub fn send(&self, command: Command) -> Result<(), String> {
        self.request("POST", "/api/command", Some(json!(command).to_string()))
            .map(drop)
    }

    pub fn set_enabled(&self, name: &str, on: bool) -> Result<(), String> {
        let body = json!({"name": name, "on": on}).to_string();
        self.request("POST", "/api/enable", Some(body)).map(drop)
    }

    pub fn blink(&self, name: &str) -> Result<(), String> {
        let body = json!({ "name": name }).to_string();
        self.request("POST", "/api/identify", Some(body)).map(drop)
    }

    fn put_room(&self, room: &str) -> Result<(), String> {
        self.request("PUT", "/api/room", Some(room.into()))
            .map(drop)
    }
}

/// Griff der Oberfläche auf die Kopplung.
pub struct Remote {
    orders: Sender<Order>,
    /// Noch nicht abgeschickte Aufträge; solange gilt der Stand der App.
    queued: Arc<AtomicUsize>,
    status: Arc<Mutex<Status>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// "homeassistant.local" zu "http://homeassistant.local:8765".
pub fn base_url(input: &str) -> String {
    let rest = input.trim().trim_start_matches("http://");
    let authority = rest.split('/').next().unwrap_or_default();
    let with_port = authority
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    if with_port {
        format!("http://{authority}")
    } else {
        format!("http://{authority}:{PORT}")
    }
}

/// Der Teil der Einstellungen, der der App gehört, als JSON.
fn room(scene: &Scene) -> String {
    let mut settings = Settings::capture(scene, None);
    settings.effect = Effect::Solid;
    settings.color = Rgb::default();
    settings.speed = 1.0;
    settings.brightness = 1.0;
    settings.power = true;
    serde_json::to_string(&settings).unwrap_or_default()
}

impl Remote {
    pub fn start(scene: &Arc<Mutex<Scene>>) -> Remote {
        let (orders, inbox) = mpsc::channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let status = Arc::new(Mutex::new(Status::default()));
        let worker = Worker {
            scene: Arc::downgrade(scene),
            inbox,
            queued: queued.clone(),
            status: status.clone(),
            api: None,
            pushed: String::new(),
        };
        Remote {
            orders,
            queued,
            status,
            thread: Some(std::thread::spawn(move || worker.run())),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().expect("Status-Lock").clone()
    }

    fn order(&self, order: Order) {
        self.queued.fetch_add(1, Ordering::SeqCst);
        let _ = self.orders.send(order);
    }

    /// Ab jetzt steuert der Dienst. `scene.remote` setzt der Aufrufer.
    pub fn pair(&self, pairing: Pairing) {
        self.order(Order::Pair(pairing));
    }

    pub fn unpair(&self) {
        self.order(Order::Unpair);
    }

    pub fn send(&self, command: Command) {
        self.order(Order::Send(command));
    }

    pub fn identify(&self, name: &str) {
        self.order(Order::Identify(name.into()));
    }

    pub fn enable(&self, name: &str, on: bool) {
        self.order(Order::Enable(name.into(), on));
    }

    /// Ausstehendes noch abschicken, dann enden.
    pub fn stop(&mut self) {
        self.order(Order::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    scene: Weak<Mutex<Scene>>,
    inbox: Receiver<Order>,
    queued: Arc<AtomicUsize>,
    status: Arc<Mutex<Status>>,
    api: Option<Api>,
    /// Zuletzt übertragener Raum.
    pushed: String,
}

impl Worker {
    fn run(mut self) {
        loop {
            let mut orders = match self.inbox.recv_timeout(TICK) {
                Ok(order) => vec![order],
                Err(RecvTimeoutError::Timeout) => Vec::new(),
                Err(RecvTimeoutError::Disconnected) => return,
            };
            orders.extend(self.inbox.try_iter());
            let taken = orders.len();
            let mut commands: Vec<Command> = Vec::new();
            let mut names = Vec::new();
            let mut switched = Vec::new();
            let mut stop = false;
            for order in orders {
                match order {
                    Order::Pair(pairing) => {
                        self.api = Some(Api::new(pairing));
                        self.pushed.clear();
                        self.publish(State::Connecting, None);
                    }
                    Order::Unpair => {
                        self.api = None;
                        commands.clear();
                        self.publish(State::Off, Some(Report::default()));
                    }
                    Order::Send(command) => {
                        // Beim Ziehen eines Reglers zählt nur der letzte Wert.
                        let kind = std::mem::discriminant(&command);
                        commands.retain(|c| std::mem::discriminant(c) != kind);
                        commands.push(command);
                    }
                    Order::Identify(name) => names.push(name),
                    Order::Enable(name, on) => switched.push((name, on)),
                    Order::Stop => stop = true,
                }
            }
            let result = self.sync(&commands, &names, &switched);
            self.queued.fetch_sub(taken, Ordering::SeqCst);
            match result {
                Ok(Some(report)) => self.apply(report),
                Ok(None) => {}
                Err(why) => self.publish(State::Failed(why), None),
            }
            if stop {
                return;
            }
        }
    }

    fn publish(&self, state: State, report: Option<Report>) {
        let mut status = self.status.lock().expect("Status-Lock");
        status.state = state;
        if let Some(report) = report {
            status.report = report;
        }
    }

    /// Den Stand des Dienstes zeigen, außer die App hat gerade selbst etwas geändert.
    fn apply(&self, report: Report) {
        if let Some(scene) = self.scene.upgrade() {
            let mut scene = scene.lock().expect("Scene-Lock");
            if scene.remote && self.queued.load(Ordering::SeqCst) == 0 {
                report.show_in(&mut scene);
            }
        }
        self.publish(State::Connected, Some(report));
    }

    fn sync(
        &mut self,
        commands: &[Command],
        names: &[String],
        switched: &[(String, bool)],
    ) -> Result<Option<Report>, String> {
        let (Some(api), Some(scene)) = (&self.api, self.scene.upgrade()) else {
            return Ok(None);
        };
        let current = room(&scene.lock().expect("Scene-Lock"));
        if current != self.pushed {
            api.put_room(&current)?;
            self.pushed = current;
        }
        for (name, on) in switched {
            api.set_enabled(name, *on)?;
        }
        for command in commands {
            api.send(*command)?;
        }
        for name in names {
            api.blink(name)?;
        }
        api.report().map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_gets_scheme_and_port() {
        assert_eq!(
            base_url("homeassistant.local"),
            "http://homeassistant.local:8765"
        );
        assert_eq!(base_url(" http://10.0.0.2:9000/ "), "http://10.0.0.2:9000");
    }
}
