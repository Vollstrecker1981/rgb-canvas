//! Verbindung zu Home Assistant über dessen WebSocket-Schnittstelle.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const CONNECT: Duration = Duration::from_secs(8);
const ANSWER: Duration = Duration::from_secs(15);
/// So lange wartet ein Blick nach neuen Antworten höchstens.
const POLL: Duration = Duration::from_millis(5);

#[derive(Debug, PartialEq)]
pub enum Error {
    /// Der Zugangsschlüssel wurde abgelehnt.
    Denied,
    /// Netzwerk oder Gegenstelle; mit Erklärung für die Oberfläche.
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Denied => f.write_str(
                "Home Assistant lehnt den Zugangsschlüssel ab. Lege einen neuen an und trage ihn ein.",
            ),
            Error::Failed(why) => f.write_str(why),
        }
    }
}

fn failed(what: &str, error: impl std::fmt::Display) -> Error {
    Error::Failed(format!("{what} ({error})"))
}

/// Eine Lampe, wie Home Assistant sie kennt.
#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    pub entity: String,
    pub name: String,
    pub area: String,
    /// Integration, z. B. "yeelight", "esphome" oder "zha".
    pub platform: String,
    pub color: bool,
    pub dimmable: bool,
    pub transition: bool,
}

/// "ha.local:8123" oder "https://…" in die Adresse der Schnittstelle übersetzen.
/// Liefert (Adresse, Rechner, Port).
pub fn socket_address(input: &str) -> Result<(String, String, u16), Error> {
    let input = input.trim();
    let (secure, rest) = match input.split_once("://") {
        Some(("http" | "ws", rest)) => (false, rest),
        Some(("https" | "wss", rest)) => (true, rest),
        Some(_) => {
            return Err(Error::Failed(
                "Die Adresse beginnt mit http:// oder https://.".into(),
            ))
        }
        None => (false, input),
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    // Eine ausgeschriebene Schnittstelle bleibt, z. B. die interne für Add-ons.
    let direct = path.ends_with("websocket");
    let usual = match (secure, direct) {
        (true, _) => 443,
        (false, true) => 80,
        (false, false) => 8123,
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (
            host,
            port.parse()
                .map_err(|_| Error::Failed("Der Port in der Adresse ist keine Zahl.".into()))?,
        ),
        // Ohne Angabe: der übliche Port.
        _ => (authority, usual),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || host.contains(['@', ' ']) {
        return Err(Error::Failed(
            "Bitte die Adresse deines Home Assistant eintragen.".into(),
        ));
    }
    let shown = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let scheme = if secure { "wss" } else { "ws" };
    Ok((
        format!(
            "{scheme}://{shown}:{port}/{}",
            if direct { path } else { "api/websocket" }
        ),
        host.to_string(),
        port,
    ))
}

pub struct Client {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    /// Zweiter Griff auf dieselbe Verbindung, um die Wartezeit umzustellen.
    tcp: TcpStream,
    next: u64,
    /// Antworten, die beim Warten auf eine andere eingetroffen sind.
    early: Vec<(u64, bool, Value)>,
}

impl Client {
    pub fn connect(url: &str, token: &str) -> Result<Client, Error> {
        let (address, host, port) = socket_address(url)?;
        // Fehlt nur, wenn schon einer gesetzt ist.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let unreachable = |e: &dyn std::fmt::Display| {
            failed(
                &format!("{host}:{port} ist nicht erreichbar. Stimmt die Adresse?"),
                e,
            )
        };
        let mut last = None;
        let mut tcp = None;
        for target in (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| unreachable(&e))?
        {
            match TcpStream::connect_timeout(&target, CONNECT) {
                Ok(stream) => {
                    tcp = Some(stream);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        let Some(tcp) = tcp else {
            return Err(match last {
                Some(e) => unreachable(&e),
                None => unreachable(&"keine Adresse gefunden"),
            });
        };
        let setup = |e| failed("Verbindung nicht einrichtbar", e);
        tcp.set_read_timeout(Some(ANSWER)).map_err(setup)?;
        tcp.set_write_timeout(Some(ANSWER)).map_err(setup)?;
        let handle = tcp.try_clone().map_err(setup)?;
        let (socket, _) = tungstenite::client_tls(address, tcp)
            .map_err(|e| failed("Unter dieser Adresse antwortet kein Home Assistant.", e))?;
        let mut client = Client {
            socket,
            tcp: handle,
            next: 1,
            early: Vec::new(),
        };
        if client.receive()?["type"] != "auth_required" {
            return Err(Error::Failed("Das ist kein Home Assistant.".into()));
        }
        client.send(json!({"type": "auth", "access_token": token.trim()}))?;
        match client.receive()?["type"].as_str() {
            Some("auth_ok") => Ok(client),
            _ => Err(Error::Denied),
        }
    }

    fn send(&mut self, message: Value) -> Result<(), Error> {
        self.socket
            .send(Message::text(message.to_string()))
            .map_err(|e| failed("Verbindung zu Home Assistant unterbrochen.", e))
    }

    /// Nächste Nachricht; wartet höchstens so lange wie eingestellt.
    fn read(&mut self) -> Result<Option<Value>, Error> {
        match self.socket.read() {
            Ok(Message::Text(text)) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| failed("Unverständliche Antwort.", e)),
            Ok(Message::Close(_)) => Err(Error::Failed(
                "Home Assistant hat die Verbindung beendet.".into(),
            )),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                Ok(None)
            }
            Err(e) => Err(failed("Verbindung zu Home Assistant unterbrochen.", e)),
        }
    }

    fn receive(&mut self) -> Result<Value, Error> {
        let start = Instant::now();
        loop {
            if let Some(message) = self.read()? {
                return Ok(message);
            }
            if start.elapsed() > ANSWER {
                return Err(Error::Failed("Home Assistant antwortet nicht.".into()));
            }
        }
    }

    /// Befehl abschicken, ohne zu warten; gibt die Nummer zurück.
    pub fn request(&mut self, mut message: Value) -> Result<u64, Error> {
        let id = self.next;
        self.next += 1;
        message["id"] = json!(id);
        self.send(message)?;
        Ok(id)
    }

    /// Nächste Meldung eines Abonnements; wartet höchstens `wait`.
    pub fn event(&mut self, wait: Duration) -> Result<Option<Value>, Error> {
        let _ = self.tcp.set_read_timeout(Some(wait));
        let start = Instant::now();
        let result = loop {
            match self.read() {
                Ok(Some(message)) if message["type"] == "event" => break Ok(Some(message)),
                Ok(Some(_)) if start.elapsed() < wait => {}
                Ok(_) => break Ok(None),
                Err(e) => break Err(e),
            }
        };
        let _ = self.tcp.set_read_timeout(Some(ANSWER));
        result
    }

    /// Befehl abschicken und auf die Antwort warten.
    pub fn ask(&mut self, message: Value) -> Result<Value, Error> {
        let id = self.request(message)?;
        let start = Instant::now();
        loop {
            let answer = self.receive()?;
            if answer["type"] == "result" {
                let success = answer["success"] == true;
                if answer["id"] == id {
                    return if success {
                        Ok(answer["result"].clone())
                    } else {
                        Err(failed(
                            "Home Assistant meldet einen Fehler.",
                            &answer["error"]["message"],
                        ))
                    };
                }
                if let Some(other) = answer["id"].as_u64() {
                    self.early.push((other, success, Value::Null));
                }
            }
            if start.elapsed() > ANSWER {
                return Err(Error::Failed("Home Assistant antwortet nicht.".into()));
            }
        }
    }

    /// Inzwischen eingetroffene Antworten als (Nummer, gelungen).
    pub fn answers(&mut self) -> Result<Vec<(u64, bool)>, Error> {
        let mut found: Vec<(u64, bool)> =
            self.early.drain(..).map(|(id, ok, _)| (id, ok)).collect();
        let _ = self.tcp.set_read_timeout(Some(POLL));
        let result = loop {
            match self.read() {
                Ok(Some(message)) if message["type"] == "result" => {
                    if let Some(id) = message["id"].as_u64() {
                        found.push((id, message["success"] == true));
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => break Ok(found),
                Err(e) => break Err(e),
            }
        };
        let _ = self.tcp.set_read_timeout(Some(ANSWER));
        result
    }

    /// Dienst aufrufen, z. B. `light.turn_on`; wartet nicht auf die Antwort.
    pub fn call(
        &mut self,
        domain: &str,
        service: &str,
        entity: &str,
        data: Value,
    ) -> Result<u64, Error> {
        self.request(json!({
            "type": "call_service",
            "domain": domain,
            "service": service,
            "service_data": data,
            "target": {"entity_id": entity},
        }))
    }

    /// Aktuelle Zustände aller Lampen nach Entity.
    pub fn states(&mut self) -> Result<HashMap<String, Value>, Error> {
        let states = self.ask(json!({"type": "get_states"}))?;
        Ok(states
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["entity_id"].as_str()?.to_string(), s.clone())))
            .filter(|(id, _)| id.starts_with("light."))
            .collect())
    }

    /// Alle Lampen, die sich färben oder dimmen lassen.
    pub fn lights(&mut self) -> Result<Vec<Light>, Error> {
        let states = self.states()?;
        let entities = self.ask(json!({"type": "config/entity_registry/list"}))?;
        let devices = self.ask(json!({"type": "config/device_registry/list"}))?;
        let areas = self.ask(json!({"type": "config/area_registry/list"}))?;
        Ok(collect(&states, &entities, &devices, &areas))
    }
}

/// Zustände und Verzeichnisse zu einer sortierten Lampenliste zusammenführen.
fn collect(
    states: &HashMap<String, Value>,
    entities: &Value,
    devices: &Value,
    areas: &Value,
) -> Vec<Light> {
    let by = |list: &Value, key: &str| -> HashMap<String, Value> {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| Some((v[key].as_str()?.to_string(), v.clone())))
            .collect()
    };
    let entities = by(entities, "entity_id");
    let devices = by(devices, "id");
    let areas = by(areas, "area_id");
    let mut lights: Vec<Light> = states
        .iter()
        .filter_map(|(entity, state)| {
            let entry = entities.get(entity);
            let field = |key: &str| entry.and_then(|e| e[key].as_str()).unwrap_or_default();
            let platform = field("platform").to_string();
            // Browser-Bildschirme sind keine Lampen; Verstecktes bleibt versteckt.
            let hidden = entry.is_some_and(|e| !e["hidden_by"].is_null());
            if platform == "browser_mod" || hidden {
                return None;
            }
            let attributes = &state["attributes"];
            let modes: Vec<&str> = attributes["supported_color_modes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let color = modes
                .iter()
                .any(|m| ["hs", "rgb", "rgbw", "rgbww", "xy"].contains(m));
            let dimmable = color || modes.iter().any(|&m| m != "onoff" && m != "unknown");
            if !dimmable {
                return None;
            }
            let area = entry
                .and_then(|e| e["area_id"].as_str())
                .or_else(|| {
                    devices
                        .get(field("device_id"))
                        .and_then(|d| d["area_id"].as_str())
                })
                .and_then(|id| areas.get(id))
                .and_then(|a| a["name"].as_str())
                .unwrap_or_default();
            Some(Light {
                entity: entity.clone(),
                name: attributes["friendly_name"]
                    .as_str()
                    .unwrap_or(entity)
                    .to_string(),
                area: area.to_string(),
                platform,
                color,
                dimmable,
                transition: attributes["supported_features"].as_u64().unwrap_or(0) & 32 != 0,
            })
        })
        .collect();
    // Nach Bereich, ohne Bereich zuletzt.
    lights.sort_by(|a, b| {
        (a.area.is_empty(), &a.area, &a.name).cmp(&(b.area.is_empty(), &b.area, &b.name))
    });
    lights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_completed() {
        let url = |s| socket_address(s).map(|a| a.0);
        assert_eq!(url("ha.local").unwrap(), "ws://ha.local:8123/api/websocket");
        assert_eq!(
            url(" http://192.168.1.5:8123/lovelace ").unwrap(),
            "ws://192.168.1.5:8123/api/websocket"
        );
        assert_eq!(
            url("https://x.example.org").unwrap(),
            "wss://x.example.org:443/api/websocket"
        );
        assert_eq!(
            url("ws://supervisor/core/websocket").unwrap(),
            "ws://supervisor:80/core/websocket"
        );
        assert!(url("").is_err() && url("ftp://x").is_err());
    }

    #[test]
    fn only_dimmable_lamps_with_their_area() {
        let light = |id: &str, modes: &[&str]| {
            (
                id.to_string(),
                json!({"attributes": {"friendly_name": id, "supported_color_modes": modes}}),
            )
        };
        let states = HashMap::from([
            light("light.sofa", &["hs", "color_temp"]),
            light("light.flur", &["brightness"]),
            light("light.schalter", &["onoff"]),
            light("light.tablet", &["rgb"]),
        ]);
        let entities = json!([
            {"entity_id": "light.sofa", "platform": "yeelight", "device_id": "d1"},
            {"entity_id": "light.tablet", "platform": "browser_mod"},
        ]);
        let devices = json!([{"id": "d1", "area_id": "wz"}]);
        let areas = json!([{"area_id": "wz", "name": "Wohnzimmer"}]);
        let lights = collect(&states, &entities, &devices, &areas);
        let summary: Vec<_> = lights
            .iter()
            .map(|l| (l.entity.as_str(), l.area.as_str(), l.color))
            .collect();
        assert_eq!(
            summary,
            [
                ("light.sofa", "Wohnzimmer", true),
                ("light.flur", "", false)
            ]
        );
    }
}
