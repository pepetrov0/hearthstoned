fn main() {
    println!("cargo:rerun-if-changed=assets/logo.ico");
    // The icon of the .exe; GPUI also uses it for the window, under resource id 1.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/logo.ico")
            .compile()
            .expect("cannot embed the icon");
    }
}
