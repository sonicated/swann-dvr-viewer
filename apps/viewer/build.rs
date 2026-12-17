//! Windows: embed the application icon and version details in the
//! executable, so Explorer, the taskbar and shortcuts show them.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon.ico")
            .set("ProductName", "Swann DVR Viewer")
            .set("FileDescription", "Swann DVR Viewer");
        if let Err(e) = res.compile() {
            // A missing resource compiler must not stop the build.
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
