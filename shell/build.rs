fn main() {
    let commands = tauri_build::AppManifest::new().commands(&["server", "open_url", "open_folder"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands)).expect("tauri-build failed");
}
