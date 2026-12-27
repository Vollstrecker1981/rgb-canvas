//! Richtet ein, dass OpenRGB und der Hintergrunddienst beim Anmelden starten.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{claude_setup, openrgb, pc};

const SERVER: [&str; 4] = ["--server", "--server-host", "127.0.0.1", "--startminimized"];

fn find(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
}

/// Ein Wort für die Zeile `Exec=` einer `.desktop`-Datei.
fn quote(word: &str) -> String {
    let mut out = String::from("\"");
    for c in word.chars() {
        match c {
            // Die Datei selbst braucht den Schrägstrich noch einmal.
            '"' | '`' | '$' => out.push_str("\\\\"),
            '\\' => out.push_str("\\\\\\"),
            '%' => out.push('%'),
            _ => {}
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn entry(name: &str, program: &Path, arguments: &[&str]) -> String {
    let mut exec = quote(&program.to_string_lossy());
    for argument in arguments {
        exec.push(' ');
        exec.push_str(argument);
    }
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nTerminal=false\n")
}

/// Die zwei Einträge; `config` ist `~/.config`.
fn files(config: &Path) -> [PathBuf; 2] {
    let folder = config.join("autostart");
    [
        folder.join("rgb-canvas-openrgb.desktop"),
        folder.join("rgb-canvas-pc.desktop"),
    ]
}

pub fn enabled(config: &Path) -> bool {
    files(config)[1].is_file()
}

/// Löst das Programm vom Fenster, damit es beim Schließen weiterläuft.
fn start(program: &Path, arguments: &[&str]) -> std::io::Result<()> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn stop(settings: &Path) {
    if let Some(status) = pc::running(settings).filter(|s| s.pid > 1) {
        let _ = Command::new("kill").arg(status.pid.to_string()).status();
        for _ in 0..50 {
            if pc::running(settings).is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

/// Den Dienst neu starten, wenn er noch von einer älteren Fassung stammt.
pub fn update(settings: &Path) {
    let old = pc::running(settings).is_some_and(|s| s.version != env!("RGB_CANVAS_VERSION"));
    if old {
        stop(settings);
        if let Ok(program) = claude_setup::program() {
            let _ = start(&program, &["pc"]);
        }
    }
}

/// Einrichten und sofort starten. Liefert eine Meldung, wenn etwas fehlt.
pub fn enable(config: &Path, settings: &Path) -> Result<(), String> {
    let server = find("openrgb")
        .ok_or("OpenRGB ist nicht installiert. Im Terminal: sudo pacman -S openrgb")?;
    let program = claude_setup::program().map_err(|e| e.to_string())?;
    let [server_entry, own_entry] = files(config);
    let write = |file: &Path, text: String| {
        std::fs::create_dir_all(config.join("autostart"))?;
        std::fs::write(file, text)
    };
    write(
        &server_entry,
        entry("OpenRGB (rgb-canvas)", &server, &SERVER),
    )
    .and_then(|()| write(&own_entry, entry("rgb-canvas PC-Geräte", &program, &["pc"])))
    .map_err(|e| format!("Autostart nicht eingerichtet: {e}"))?;
    if std::net::TcpStream::connect(openrgb::ADDRESS).is_err() {
        start(&server, &SERVER).map_err(|e| format!("OpenRGB startet nicht: {e}"))?;
    }
    stop(settings);
    start(&program, &["pc"]).map_err(|e| format!("Hintergrunddienst startet nicht: {e}"))
}

/// Autostart entfernen und den Dienst beenden; die Geräte bekommen ihren alten
/// Zustand zurück. OpenRGB selbst bleibt offen.
pub fn disable(config: &Path, settings: &Path) {
    for file in files(config) {
        let _ = std::fs::remove_file(file);
    }
    stop(settings);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_line_survives_odd_paths() {
        let text = entry("x", Path::new("/home/a b/$x%.AppImage"), &["pc"]);
        assert!(
            text.contains(r#"Exec="/home/a b/\\$x%%.AppImage" pc"#),
            "{text}"
        );
    }
}
