fn main() {
    // tauri-build compiles the Windows resource file itself:
    // exe icon is taken from icons/icon.ico (bundle icon list is empty),
    // version info comes from Cargo.toml.
    tauri_build::build();
}
