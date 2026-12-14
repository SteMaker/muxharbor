//! Embeds the application icon into muxharbor.exe on Windows. (The window icon is
//! set at runtime from assets/muxharbor-128.rgba on every platform.)

fn main() {
    println!("cargo:rerun-if-changed=../../assets/muxharbor.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/muxharbor.ico");
        // A missing resource compiler (e.g. cross-compiling without windres)
        // only costs the .exe icon, not the build.
        if let Err(e) = res.compile() {
            println!("cargo:warning=muxharbor.exe icon not embedded: {e}");
        }
    }
}
