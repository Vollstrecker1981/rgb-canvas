//! Der Dienst ohne Oberfläche, z. B. als Add-on in Home Assistant.

use std::io::Read;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rgb_canvas::backend::FakeBackend;
use rgb_canvas::config;
use rgb_canvas::engine;
use rgb_canvas::helpers;
use rgb_canvas::lamps::{Lamps, State};
use rgb_canvas::service::{Shared, Store};
use rgb_canvas::web::{self, Access};

fn setting(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.into())
}

/// Kopplungsschlüssel lesen oder beim ersten Start erzeugen.
fn pairing_key(folder: &std::path::Path) -> Result<String, String> {
    let path = folder.join("schluessel.json");
    if let Some(key) = config::load_private::<String>(&path) {
        return Ok(key);
    }
    let mut random = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut random))
        .map_err(|e| e.to_string())?;
    let key: String = random.iter().map(|b| format!("{b:02x}")).collect();
    config::save_private(&path, &key).map_err(|e| e.to_string())?;
    Ok(key)
}

fn main() -> Result<(), String> {
    // Als Add-on stellt Home Assistant den Zugang selbst bereit.
    let (url, token) = match std::env::var("SUPERVISOR_TOKEN") {
        Ok(token) => (
            setting("RGB_HA_URL", "ws://supervisor/core/websocket"),
            token,
        ),
        Err(_) => (
            std::env::var("RGB_HA_URL").map_err(|_| "RGB_HA_URL fehlt.")?,
            std::env::var("RGB_HA_TOKEN").map_err(|_| "RGB_HA_TOKEN fehlt.")?,
        ),
    };
    let folder = PathBuf::from(setting("RGB_DATA", "/data"));
    let port = |name, default| {
        setting(name, default)
            .parse::<u16>()
            .map_err(|_| format!("{name} ist keine Portnummer."))
    };
    let ingress_from: IpAddr = setting("RGB_INGRESS_FROM", "172.30.32.2")
        .parse()
        .map_err(|_| "RGB_INGRESS_FROM ist keine Adresse.")?;

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, stop.clone()).map_err(|e| e.to_string())?;
    }

    let scene = engine::start(Box::new(FakeBackend));
    let mut store = Store::open(&folder, &mut scene.lock().expect("Scene-Lock"));
    let key = pairing_key(&folder)?;
    let shared = Shared {
        scene: scene.clone(),
        link: Arc::default(),
    };
    web::serve(
        port("RGB_INGRESS_PORT", "8099")?,
        Access::Ingress {
            from: ingress_from,
            key: key.clone(),
        },
        shared.clone(),
    )?;
    web::serve(
        port("RGB_LAN_PORT", "8765")?,
        Access::Key(key),
        shared.clone(),
    )?;

    let mut lamps = Lamps::start(&scene);
    lamps.connect(&url, &token);
    helpers::start(url, token, &scene, folder);
    println!(
        "rgb-canvas-Dienst läuft, Stand {}",
        env!("RGB_CANVAS_VERSION")
    );

    let mut shown = State::Off;
    let mut ticks = 0u32;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
        let state = lamps.status().state;
        if state != shown {
            let (connected, message) = match &state {
                State::Connected => (true, String::new()),
                State::Failed(why) => (false, why.clone()),
                State::Off | State::Connecting => (false, "Verbindet …".into()),
            };
            println!(
                "Home Assistant: {}",
                if connected { "verbunden" } else { &message }
            );
            *shared.link.lock().expect("Link-Lock") = (connected, message);
            shown = state;
        }
        ticks += 1;
        if ticks.is_multiple_of(5) {
            store.save(&scene);
        }
    }
    // Erst merken, dann zurückstellen: nach einem Neustart geht es weiter.
    store.save(&scene);
    lamps.stop();
    Ok(())
}
