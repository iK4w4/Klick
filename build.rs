//! Build script: stamp the app icon into the Windows exe's resources,
//! so Explorer, Task Manager and Alt-Tab show the Klick mark.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.compile()
            .expect("winresource: failed to stamp assets/icon.ico into the exe");
    }
}
