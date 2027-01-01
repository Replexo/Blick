use std::path::{Path, PathBuf};

use gvdb::gresource::BundleBuilder;

fn main() {
    // Text recognition links against the system's Tesseract
    pkg_config::Config::new()
        .atleast_version("5.0")
        .probe("tesseract")
        .expect("Tesseract 5 is needed for text recognition");

    // The app's icons, styles and data in one file. The place names are
    // compressed too, GLib unpacks them when they are first read.
    println!("cargo:rerun-if-changed=data/resources");
    let resources = BundleBuilder::from_directory_with_extensions(
        "/io/github/Replexo/Blick",
        Path::new("data/resources"),
        true,
        &[".ui", ".css", ".tsv"],
        &["meson.build", ".gitignore", ".license"],
    )
    .and_then(BundleBuilder::build)
    .expect("The files in data/resources could not be bundled");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("blick.gresource");
    std::fs::write(out, resources).expect("The bundled resources could not be written");

    // The addresses to fix up at start take a twentieth of the space this
    // way. Needs glibc 2.36, older than any GTK the app runs with.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    }
}
