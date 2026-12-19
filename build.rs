// Compila el pequeño fichero C que reinicia la conexión USB (solo en macOS).
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/mac/usb_reset.c");
        cc::Build::new().file("src/mac/usb_reset.c").compile("usb_reset");
        println!("cargo:rustc-link-lib=framework=IOKit");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }
}
