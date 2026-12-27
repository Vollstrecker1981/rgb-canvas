fn main() {
    #[cfg(feature = "gui")]
    slint_build::compile("ui/app.slint").expect("Slint-Oberfläche kompiliert nicht");
}
