fn main() {
    let mut attrs = tauri_build::Attributes::new();
    // Release builds always run elevated (SMART access needs admin on Windows).
    // Dev builds don't, so `cargo tauri dev` still launches from a normal terminal.
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        attrs = attrs.windows_attributes(
            tauri_build::WindowsAttributes::new().app_manifest(include_str!("windows-app-manifest.xml")),
        );
    }
    tauri_build::try_build(attrs).expect("failed to run tauri build script");
}
