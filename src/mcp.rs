//! MCP-Server über stdio: Claude startet `rgb-canvas mcp` und steuert damit über
//! den gekoppelten Dienst das Licht. Eine JSON-RPC-Nachricht je Zeile.

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{json, Value};

use crate::config::{self, Pairing};
use crate::control::Command;
use crate::effects::{Effect, Rgb, PALETTE};
use crate::remote::Api;
use crate::service::Report;

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Steuert die Lichteffekte von rgb-canvas auf den Lampen in Home \
Assistant. Vor Änderungen an einzelnen Geräten die Namen mit licht_status nachsehen.";

/// Was die Werkzeuge vom Dienst brauchen.
pub trait Service {
    fn state(&self) -> Result<Report, String>;
    fn command(&self, command: Command) -> Result<(), String>;
    fn enable(&self, name: &str, on: bool) -> Result<(), String>;
    fn identify(&self, name: &str) -> Result<(), String>;
}

impl Service for Api {
    fn state(&self) -> Result<Report, String> {
        self.report()
    }

    fn command(&self, command: Command) -> Result<(), String> {
        self.send(command)
    }

    fn enable(&self, name: &str, on: bool) -> Result<(), String> {
        self.set_enabled(name, on)
    }

    fn identify(&self, name: &str) -> Result<(), String> {
        self.blink(name)
    }
}

/// Deutsche Farbnamen; die ersten sieben sind die Farben der App.
const COLORS: [(&str, Rgb); 10] = [
    ("blau", PALETTE[0]),
    ("violett", PALETTE[1]),
    ("pink", PALETTE[2]),
    ("rot", PALETTE[3]),
    ("orange", PALETTE[4]),
    ("grün", PALETTE[5]),
    ("weiß", PALETTE[6]),
    ("warmweiß", Rgb(255, 180, 100)),
    ("gelb", Rgb(255, 220, 0)),
    ("türkis", Rgb(0, 220, 200)),
];

fn parse_color(text: &str) -> Option<Rgb> {
    let text = text.trim().to_lowercase();
    if let Some((_, color)) = COLORS.iter().find(|(name, _)| *name == text) {
        return Some(*color);
    }
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

fn parse_effect(text: &str) -> Option<Effect> {
    let text = text.trim().to_lowercase();
    Effect::ALL
        .into_iter()
        .find(|e| e.name().to_lowercase() == text || format!("{e:?}").to_lowercase() == text)
}

fn tools() -> Value {
    let none = json!({"type": "object", "properties": {}});
    let name = json!({"type": "string", "description": "Name des Geräts aus licht_status"});
    json!([
        {
            "name": "licht_status",
            "description": "Was gerade leuchtet: Effekt, Farbe, Helligkeit, Tempo und alle Geräte im Raum.",
            "inputSchema": none,
        },
        {
            "name": "licht_setzen",
            "description": "Das Licht ändern. Nur angegebene Werte ändern sich.",
            "inputSchema": {"type": "object", "properties": {
                "an": {"type": "boolean", "description": "true: Lampen folgen dem Effekt. false: Steuerung beenden, jede Lampe bekommt ihren vorherigen Zustand zurück."},
                "aus": {"type": "boolean", "description": "true: alle Lampen dunkel schalten (\"Licht aus\")."},
                "effekt": {"type": "string", "enum": Effect::ALL.map(Effect::name)},
                "farbe": {"type": "string", "description": format!("#rrggbb oder: {}. Wirkt bei Einfarbig, Atmen und Wellenringe.", COLORS.map(|c| c.0).join(", "))},
                "helligkeit": {"type": "number", "minimum": 0, "maximum": 100, "description": "Prozent"},
                "tempo": {"type": "number", "minimum": 10, "maximum": 300, "description": "Prozent, 100 ist normal"},
            }},
        },
        {
            "name": "geraet_schalten",
            "description": "Ein einzelnes Gerät im Raum ein- oder ausschalten.",
            "inputSchema": {"type": "object", "required": ["name", "an"], "properties": {
                "name": name, "an": {"type": "boolean"},
            }},
        },
        {
            "name": "geraet_finden",
            "description": "Ein Gerät zwei Sekunden blinken lassen, um es im Zimmer zu finden.",
            "inputSchema": {"type": "object", "required": ["name"], "properties": {"name": name}},
        },
    ])
}

fn status(service: &dyn Service) -> Result<String, String> {
    let report = service.state()?;
    let Rgb(r, g, b) = report.color;
    let devices: Vec<Value> = report
        .devices
        .iter()
        .map(|d| json!({"name": d.name, "echte_lampe": d.lamp, "an": d.on}))
        .collect();
    let mut status = json!({
        "lampen_folgen_dem_effekt": report.lamps_on,
        "alles_dunkel": !report.power,
        "effekt": report.effect.map(Effect::name),
        "farbe": format!("#{r:02x}{g:02x}{b:02x}"),
        "helligkeit_prozent": (report.brightness * 100.0).round(),
        "tempo_prozent": (report.speed * 100.0).round(),
        "geraete": devices,
    });
    if !report.connected {
        status["stoerung"] = json!(report.message);
    }
    Ok(status.to_string())
}

/// Erst alles prüfen, dann senden: bei einem Fehler ändert sich nichts.
fn set(service: &dyn Service, args: &Value) -> Result<String, String> {
    let flag = |key: &str| match &args[key] {
        Value::Null => Ok(None),
        v => v
            .as_bool()
            .map(Some)
            .ok_or(format!("{key} ist true oder false.")),
    };
    let percent = |key: &str| match &args[key] {
        Value::Null => Ok(None),
        v => v
            .as_f64()
            .map(|v| Some(v as f32 / 100.0))
            .ok_or(format!("{key} ist eine Zahl.")),
    };
    let text = |key: &str| args[key].as_str();
    let effect = text("effekt")
        .map(|t| parse_effect(t).ok_or(format!("Unbekannter Effekt: {t}")))
        .transpose()?;
    let color = text("farbe")
        .map(|t| parse_color(t).ok_or(format!("Unbekannte Farbe: {t}")))
        .transpose()?;
    let (on, dark) = (flag("an")?, flag("aus")?);
    let (brightness, speed) = (percent("helligkeit")?, percent("tempo")?);

    let mut commands = Vec::new();
    commands.extend(effect.map(Command::SetEffect));
    if let Some(color) = color {
        commands.push(Command::SetColor(color));
        let current = match effect {
            Some(effect) => Some(effect),
            None => service.state()?.effect,
        };
        if effect.is_none() && current.is_some_and(|e| !e.uses_color()) {
            commands.push(Command::SetEffect(Effect::Solid));
        }
    }
    commands.extend(brightness.map(Command::SetBrightness));
    commands.extend(speed.map(Command::SetSpeed));
    commands.extend(on.map(Command::SetLampControl));
    match dark {
        // Nur gesteuerte Lampen lassen sich dunkel schalten.
        Some(true) => commands.extend([Command::SetLampControl(true), Command::SetPower(false)]),
        Some(false) => commands.push(Command::SetPower(true)),
        None => {}
    }
    if commands.is_empty() {
        return Err("Nichts zu ändern angegeben.".into());
    }
    for command in commands {
        service.command(command)?;
    }
    status(service)
}

fn device<'a>(service: &dyn Service, args: &'a Value) -> Result<&'a str, String> {
    let name = args["name"].as_str().ok_or("name fehlt.")?;
    let report = service.state()?;
    if report.devices.is_empty() {
        return Err("Der Dienst meldet keine Geräte. Ist das Add-on aktuell?".into());
    }
    if report.devices.iter().any(|d| d.name == name) {
        return Ok(name);
    }
    let names: Vec<&str> = report.devices.iter().map(|d| d.name.as_str()).collect();
    Err(format!(
        "Kein Gerät namens {name}. Es gibt: {}",
        names.join(", ")
    ))
}

fn call(service: &dyn Service, tool: &str, args: &Value) -> Result<String, String> {
    match tool {
        "licht_status" => status(service),
        "licht_setzen" => set(service, args),
        "geraet_schalten" => {
            let name = device(service, args)?;
            let on = args["an"].as_bool().ok_or("an ist true oder false.")?;
            service.enable(name, on)?;
            Ok(format!("{name} ist {}.", if on { "an" } else { "aus" }))
        }
        "geraet_finden" => {
            let name = device(service, args)?;
            service.identify(name)?;
            Ok(format!("{name} blinkt jetzt zwei Sekunden."))
        }
        _ => Err(format!("Unbekanntes Werkzeug: {tool}")),
    }
}

/// Eine Nachricht beantworten. Mitteilungen ohne Nummer bekommen keine Antwort.
pub fn handle(line: &str, service: &dyn Service) -> Option<Value> {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(json!({"jsonrpc": "2.0", "id": null,
            "error": {"code": -32700, "message": "Kein JSON."}}));
    };
    let id = message.get("id")?.clone();
    let method = message["method"].as_str()?;
    let params = &message["params"];
    let result = match method {
        "initialize" => {
            let wanted = params["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS.iter().find(|&&v| v == wanted);
            json!({
                "protocolVersion": version.unwrap_or(&VERSIONS[0]),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "rgb-canvas", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let tool = params["name"].as_str().unwrap_or_default();
            let (text, failed) = match call(service, tool, &params["arguments"]) {
                Ok(text) => (text, false),
                Err(why) => (why, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": failed})
        }
        _ => {
            return Some(json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": "Unbekannte Methode."}}))
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Liest die Kopplung bei jedem Aufruf neu, damit spätes Koppeln sofort wirkt.
struct Paired<'a>(&'a Path);

impl Paired<'_> {
    fn api(&self) -> Result<Api, String> {
        config::load_private::<Pairing>(self.0)
            .map(Api::new)
            .ok_or_else(|| {
                "Noch nicht gekoppelt. In rgb-canvas unter Geräte den Dienst koppeln.".into()
            })
    }
}

impl Service for Paired<'_> {
    fn state(&self) -> Result<Report, String> {
        self.api()?.state()
    }

    fn command(&self, command: Command) -> Result<(), String> {
        self.api()?.command(command)
    }

    fn enable(&self, name: &str, on: bool) -> Result<(), String> {
        self.api()?.enable(name, on)
    }

    fn identify(&self, name: &str) -> Result<(), String> {
        self.api()?.identify(name)
    }
}

/// Bedient Claude, bis die Eingabe endet.
pub fn run(pairing: &Path) -> std::io::Result<()> {
    let service = Paired(pairing);
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = handle(&line, &service) {
            writeln!(out, "{answer}")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::DeviceState;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake(RefCell<Vec<Command>>);

    impl Service for Fake {
        fn state(&self) -> Result<Report, String> {
            Ok(Report {
                effect: Some(Effect::Rainbow),
                devices: vec![DeviceState {
                    name: "Maus".into(),
                    lamp: false,
                    on: true,
                    blink: false,
                }],
                ..Report::default()
            })
        }
        fn command(&self, command: Command) -> Result<(), String> {
            self.0.borrow_mut().push(command);
            Ok(())
        }
        fn enable(&self, _: &str, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn identify(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn tool(service: &Fake, name: &str, args: Value) -> Value {
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": args}});
        handle(&line.to_string(), service).unwrap()["result"].clone()
    }

    #[test]
    fn handshake_tools_and_notifications() {
        let fake = Fake::default();
        let start = handle(
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            &fake,
        )
        .unwrap();
        assert_eq!(start["result"]["protocolVersion"], "2025-06-18");
        assert!(handle(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            &fake
        )
        .is_none());
        let list = handle(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, &fake).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 4);
        let other = handle(
            r#"{"jsonrpc":"2.0","id":2,"method":"server/discover"}"#,
            &fake,
        );
        assert_eq!(other.unwrap()["error"]["code"], -32601);
    }

    #[test]
    fn colour_switches_to_solid_and_errors_change_nothing() {
        let fake = Fake::default();
        let bad = tool(
            &fake,
            "licht_setzen",
            json!({"helligkeit": 40, "farbe": "kariert"}),
        );
        assert_eq!(bad["isError"], true);
        assert!(fake.0.borrow().is_empty());
        tool(
            &fake,
            "licht_setzen",
            json!({"farbe": "#ff8000", "helligkeit": 40}),
        );
        assert_eq!(
            *fake.0.borrow(),
            [
                Command::SetColor(Rgb(255, 128, 0)),
                Command::SetEffect(Effect::Solid),
                Command::SetBrightness(0.4),
            ]
        );
    }

    #[test]
    fn unknown_devices_are_named() {
        let answer = tool(&Fake::default(), "geraet_finden", json!({"name": "Sofa"}));
        assert_eq!(answer["isError"], true);
        assert!(answer["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Maus"));
    }
}
