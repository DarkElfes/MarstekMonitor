//! Puts the icon into the exe as its resource 1: Windows shows it for the file, GPUI for the window and the taskbar.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon_with_id("assets/icon.ico", "1");
        resource.set("FileDescription", "Marstek Monitor");
        resource.set("ProductName", "Marstek Monitor");
        resource.compile().expect("cannot embed the icon");
    }
}
