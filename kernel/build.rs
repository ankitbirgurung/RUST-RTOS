use std::env;

fn main() {
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown-target".to_string());
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown-profile".to_string());
    let build_id = format!("{version}+{target}.{profile}");

    println!("cargo:rustc-env=NANO_RX_BUILD_ID={build_id}");
    println!("cargo:rerun-if-changed=build.rs");
}
