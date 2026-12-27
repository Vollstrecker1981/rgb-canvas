//! Trägt den MCP-Server bei Claude Code und Claude Desktop ein.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const NAME: &str = "rgb-canvas";

/// Die Datei, die Claude starten soll: das AppImage, sonst das Programm selbst.
pub fn program() -> std::io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(path) => Ok(path.into()),
        None => std::env::current_exe(),
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `claude` im Suchpfad oder an den üblichen Orten (Programme aus dem
/// Startmenü haben oft einen kürzeren Suchpfad als das Terminal).
fn claude_code() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let usual = home()
        .into_iter()
        .flat_map(|h| [h.join(".local/bin"), h.join(".claude/local")]);
    std::env::split_paths(&path)
        .chain(usual)
        .map(|folder| folder.join("claude"))
        .find(|file| file.is_file())
}

fn register_code(claude: &Path, program: &Path) -> Result<(), String> {
    let run = |args: &[&str]| {
        Command::new(claude)
            .args(args)
            .output()
            .map_err(|e| e.to_string())
    };
    // Ein alter Eintrag wird ersetzt; gibt es keinen, ist das kein Fehler.
    run(&["mcp", "remove", "--scope", "user", NAME])?;
    let program = program.to_string_lossy();
    let added = run(&["mcp", "add", "--scope", "user", NAME, "--", &program, "mcp"])?;
    if added.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&added.stderr).trim().to_string())
    }
}

/// Den Eintrag in `claude_desktop_config.json` setzen, alles andere behalten.
fn register_desktop(folder: &Path, program: &Path) -> Result<(), String> {
    let file = folder.join("claude_desktop_config.json");
    let old = match std::fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let mut config: Value = match old.as_deref().map(str::trim) {
        None | Some("") => json!({}),
        Some(text) => serde_json::from_str(text)
            .map_err(|_| format!("{} ist beschädigt und bleibt unverändert.", file.display()))?,
    };
    let servers = config
        .as_object_mut()
        .ok_or("Unerwarteter Aufbau der Einstellungsdatei.")?
        .entry("mcpServers")
        .or_insert_with(|| json!({}));
    servers
        .as_object_mut()
        .ok_or("Unerwarteter Aufbau der Einstellungsdatei.")?
        .insert(NAME.into(), json!({"command": program, "args": ["mcp"]}));
    if old.is_some() {
        std::fs::copy(&file, file.with_extension("json.bak")).map_err(|e| e.to_string())?;
    }
    let temporary = file.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    std::fs::write(&temporary, text).map_err(|e| e.to_string())?;
    std::fs::rename(temporary, file).map_err(|e| e.to_string())
}

/// Bei allem eintragen, was da ist. `config` ist der Ordner für Einstellungen
/// (`~/.config`). Liefert eine Meldung für die Oberfläche.
pub fn setup(config: &Path) -> String {
    let program = match program() {
        Ok(program) => program,
        Err(e) => return format!("Eigener Dateipfad unbekannt: {e}"),
    };
    let mut done = Vec::new();
    let mut problems = Vec::new();
    if let Some(claude) = claude_code() {
        match register_code(&claude, &program) {
            Ok(()) => done.push("Claude Code"),
            Err(why) => problems.push(format!("Claude Code: {why}")),
        }
    }
    let desktop = config.join("Claude");
    if desktop.is_dir() {
        match register_desktop(&desktop, &program) {
            Ok(()) => done.push("Claude Desktop"),
            Err(why) => problems.push(format!("Claude Desktop: {why}")),
        }
    }
    if !done.is_empty() {
        problems.insert(
            0,
            format!(
                "Eingetragen bei {}. Claude neu starten. Diese App-Datei nicht verschieben.",
                done.join(" und ")
            ),
        );
    } else if problems.is_empty() {
        problems.push("Weder Claude Code noch Claude Desktop gefunden.".into());
    }
    problems.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_keeps_the_others_and_leaves_broken_files() {
        let dir = std::env::temp_dir().join(format!("rgb-canvas-claude-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("claude_desktop_config.json");
        std::fs::write(
            &file,
            r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}}}"#,
        )
        .unwrap();
        register_desktop(&dir, Path::new("/opt/a b.AppImage")).unwrap();
        let config: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["theme"], "dark");
        assert_eq!(config["mcpServers"]["other"]["command"], "x");
        assert_eq!(config["mcpServers"][NAME]["command"], "/opt/a b.AppImage");

        std::fs::write(&file, "{ halb").unwrap();
        assert!(register_desktop(&dir, Path::new("/x")).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ halb");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
