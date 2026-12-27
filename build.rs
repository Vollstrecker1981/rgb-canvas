fn main() {
    // Kennung des Stands, damit man sieht, welche Testversion läuft.
    let commit = std::env::var("GITHUB_SHA").ok().or_else(|| {
        let output = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()?;
        String::from_utf8(output.stdout).ok()
    });
    let short: String = commit.unwrap_or_default().trim().chars().take(7).collect();
    println!(
        "cargo:rustc-env=RGB_CANVAS_VERSION={}",
        if short.is_empty() {
            "unbekannt"
        } else {
            &short
        }
    );
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/refs/heads");
    println!("cargo:rerun-if-changed=ui");

    #[cfg(feature = "gui")]
    slint_build::compile("ui/app.slint").expect("Slint-Oberfläche kompiliert nicht");
}
