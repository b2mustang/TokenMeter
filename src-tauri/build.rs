fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&["get_app_status"]);
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    tauri_build::try_build(attributes).expect("could not build the desktop application manifest");
}
