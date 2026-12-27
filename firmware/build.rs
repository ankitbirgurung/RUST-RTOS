use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let manifest =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let platform = manifest.join("../platforms/mps2-an386");

    fs::copy(platform.join("memory.x"), out.join("memory.x"))
        .expect("copy platforms/mps2-an386/memory.x into OUT_DIR");
    fs::copy(platform.join("device.x"), out.join("device.x"))
        .expect("copy platforms/mps2-an386/device.x into OUT_DIR");

    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=../platforms/mps2-an386/memory.x");
    println!("cargo:rerun-if-changed=../platforms/mps2-an386/device.x");
    println!("cargo:rerun-if-changed=build.rs");
}
