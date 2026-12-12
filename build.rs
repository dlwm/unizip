fn main() {
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_some() {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
            println!("cargo:rerun-if-changed=native/finder_drag.m");
            cc::Build::new()
                .file("native/finder_drag.m")
                .flag("-fobjc-arc")
                .compile("finder_drag");
        }
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            println!("cargo:rerun-if-changed=native/explorer_drag.cpp");
            cc::Build::new()
                .cpp(true)
                .file("native/explorer_drag.cpp")
                .compile("explorer_drag");
            println!("cargo:rustc-link-lib=ole32");
            println!("cargo:rustc-link-lib=shell32");
            println!("cargo:rustc-link-lib=uuid");
            println!("cargo:rustc-link-lib=advapi32");
            println!("cargo:rerun-if-changed=native/password_dialog.rc");
            let windows = tauri_build::WindowsAttributes::new()
                .append_rc_content(include_str!("native/password_dialog.rc"));
            tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
                .expect("Tauri build");
        } else {
            tauri_build::build();
        }
    }
}
