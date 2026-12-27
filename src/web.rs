//! Kleiner Webserver des Dienstes: die Seite für Home Assistant (Ingress) und
//! die Schnittstelle für die PC-App im Heimnetz.

use std::io::Read;
use std::net::IpAddr;

use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::config::Settings;
use crate::control::Command;
use crate::effects::{Effect, PALETTE};
use crate::service::{self, Shared};

const PAGE: &str = include_str!("../web/index.html");
const FONT: &[u8] = include_bytes!("../ui/fonts/Barlow-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../ui/fonts/Barlow-SemiBold.ttf");
const LARGEST: u64 = 1 << 20;

/// Wer hereindarf.
#[derive(Clone)]
pub enum Access {
    /// Seite in Home Assistant: nur von diesem Rechner, Anmeldung macht Home Assistant.
    Ingress { from: IpAddr, key: String },
    /// Heimnetz: nur die Schnittstelle, mit Kopplungsschlüssel.
    Key(String),
}

pub struct Answer {
    pub status: u16,
    pub kind: &'static str,
    pub body: Vec<u8>,
}

fn answer(status: u16, kind: &'static str, body: impl Into<Vec<u8>>) -> Answer {
    Answer {
        status,
        kind,
        body: body.into(),
    }
}

fn data(value: Value) -> Answer {
    answer(200, "application/json", value.to_string())
}

fn refuse(status: u16, why: &str) -> Answer {
    answer(status, "text/plain; charset=utf-8", why)
}

/// Vergleich, dessen Dauer nicht verrät, wie viel vom Schlüssel stimmt.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// Auswahllisten, damit Seite und App dasselbe anbieten.
fn catalog() -> Value {
    json!({
        "effects": Effect::ALL.map(|e| json!({
            "id": e, "name": e.name(), "uses_color": e.uses_color(),
        })),
        "colors": PALETTE,
    })
}

/// Eine Anfrage beantworten, ohne Netzwerk, damit sie prüfbar ist.
#[allow(clippy::too_many_arguments)]
pub fn respond(
    shared: &Shared,
    access: &Access,
    from: Option<IpAddr>,
    authorization: &str,
    json_body: bool,
    method: &Method,
    path: &str,
    body: &str,
) -> Answer {
    let ingress = match access {
        Access::Ingress { from: only, .. } => {
            if from != Some(*only) {
                return refuse(403, "Nur über Home Assistant erreichbar.");
            }
            true
        }
        Access::Key(key) => {
            let given = authorization.strip_prefix("Bearer ").unwrap_or_default();
            if !same(given, key) {
                return refuse(401, "Kopplungsschlüssel fehlt oder ist falsch.");
            }
            false
        }
    };
    let path = path.split('?').next().unwrap_or_default();
    match (method, path) {
        (Method::Get, "/") if ingress => answer(200, "text/html; charset=utf-8", PAGE),
        (Method::Get, "/barlow.ttf") if ingress => answer(200, "font/ttf", FONT),
        (Method::Get, "/barlow-bold.ttf") if ingress => answer(200, "font/ttf", FONT_BOLD),
        (Method::Get, "/api/pairing") => match access {
            Access::Ingress { key, .. } => data(json!({ "key": key })),
            Access::Key(_) => refuse(404, "Unbekannt."),
        },
        (Method::Get, "/api/catalog") => data(catalog()),
        (Method::Get, "/api/state") => data(json!(shared.report())),
        // Nur JSON: fremde Webseiten können das nicht ohne Rückfrage schicken.
        (Method::Post | Method::Put, _) if !json_body => refuse(415, "Erwartet JSON."),
        (Method::Post, "/api/command") => match serde_json::from_str::<Command>(body) {
            Ok(command) => {
                service::command(&mut shared.scene.lock().expect("Scene-Lock"), command);
                data(json!(shared.report()))
            }
            Err(_) => refuse(400, "Unbekannter Befehl."),
        },
        (Method::Post, "/api/identify") => {
            let name = serde_json::from_str::<Value>(body).ok();
            let name = name.as_ref().and_then(|v| v["name"].as_str());
            let mut scene = shared.scene.lock().expect("Scene-Lock");
            match scene
                .devices
                .iter()
                .position(|d| Some(&*d.info.name) == name)
            {
                Some(i) => {
                    scene.identify(i);
                    data(json!({}))
                }
                None => refuse(404, "Gerät nicht gefunden."),
            }
        }
        (Method::Post, "/api/enable") => {
            let body = serde_json::from_str::<Value>(body).unwrap_or_default();
            match (body["name"].as_str(), body["on"].as_bool()) {
                (Some(name), Some(on)) => {
                    let mut scene = shared.scene.lock().expect("Scene-Lock");
                    if service::enable(&mut scene, name, on) {
                        data(json!({}))
                    } else {
                        refuse(404, "Gerät nicht gefunden.")
                    }
                }
                _ => refuse(400, "Erwartet name und on."),
            }
        }
        (Method::Put, "/api/room") => match serde_json::from_str::<Settings>(body) {
            Ok(settings) => {
                service::take_room(&mut shared.scene.lock().expect("Scene-Lock"), settings);
                data(json!({}))
            }
            Err(_) => refuse(400, "Unverständlicher Raum."),
        },
        _ => refuse(404, "Unbekannt."),
    }
}

fn header(request: &Request, name: &'static str) -> String {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str().to_string())
        .unwrap_or_default()
}

/// In einem eigenen Thread auf `port` lauschen.
pub fn serve(port: u16, access: Access, shared: Shared) -> Result<(), String> {
    let server = Server::http(("0.0.0.0", port)).map_err(|e| format!("Port {port}: {e}"))?;
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let read = request.as_reader().take(LARGEST).read_to_string(&mut body);
            let result = match read {
                Ok(_) => respond(
                    &shared,
                    &access,
                    request.remote_addr().map(|a| a.ip()),
                    &header(&request, "Authorization"),
                    header(&request, "Content-Type").starts_with("application/json"),
                    &request.method().clone(),
                    request.url(),
                    &body,
                ),
                Err(_) => refuse(400, "Unlesbar."),
            };
            let mut response = Response::from_data(result.body).with_status_code(result.status);
            for (name, value) in [("Content-Type", result.kind), ("Cache-Control", "no-store")] {
                if let Ok(header) = Header::from_bytes(name, value) {
                    response.add_header(header);
                }
            }
            let _ = request.respond(response);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, FakeBackend};
    use crate::engine::Scene;
    use std::sync::{Arc, Mutex};

    fn shared() -> Shared {
        Shared {
            scene: Arc::new(Mutex::new(Scene::new(FakeBackend.devices()))),
            link: Arc::default(),
        }
    }

    fn ask(access: &Access, from: &str, auth: &str, method: Method, path: &str, body: &str) -> u16 {
        let from = from.parse().ok();
        respond(&shared(), access, from, auth, true, &method, path, body).status
    }

    #[test]
    fn lan_needs_the_key_and_offers_no_page() {
        let lan = Access::Key("geheim".into());
        let get = |auth, path| ask(&lan, "192.168.1.9", auth, Method::Get, path, "");
        assert_eq!(get("", "/api/state"), 401);
        assert_eq!(get("Bearer falsch", "/api/state"), 401);
        assert_eq!(get("Bearer geheim", "/api/state"), 200);
        assert_eq!(get("Bearer geheim", "/"), 404);
        assert_eq!(get("Bearer geheim", "/api/pairing"), 404);
    }

    #[test]
    fn ingress_only_from_home_assistant() {
        let ingress = Access::Ingress {
            from: "172.30.32.2".parse().unwrap(),
            key: "geheim".into(),
        };
        let get = |from, path| ask(&ingress, from, "", Method::Get, path, "");
        assert_eq!(get("192.168.1.9", "/"), 403);
        assert_eq!(get("172.30.32.2", "/"), 200);
        assert_eq!(get("172.30.32.2", "/api/pairing"), 200);
        let post = |body| {
            ask(
                &ingress,
                "172.30.32.2",
                "",
                Method::Post,
                "/api/command",
                body,
            )
        };
        assert_eq!(post(r#"{"SetBrightness":0.5}"#), 200);
        assert_eq!(post("nein"), 400);
    }

    #[test]
    fn forms_from_other_sites_are_refused() {
        let lan = Access::Key("k".into());
        let answer = respond(
            &shared(),
            &lan,
            None,
            "Bearer k",
            false,
            &Method::Post,
            "/api/command",
            r#"{"SetPower":false}"#,
        );
        assert_eq!(answer.status, 415);
    }
}
