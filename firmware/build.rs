use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Returns the compiler/archiver path from an environment override or PATH.
fn tool_from_env(key: &str, default: &str) -> OsString {
    env::var_os(key).unwrap_or_else(|| OsString::from(default))
}

/// Runs a tool and reports a clear error if the Arm GNU Toolchain is missing.
fn run_tool(tool: &OsString, args: &[OsString], what: &str) -> std::process::Output {
    match Command::new(tool).args(args).output() {
        Ok(output) => output,
        Err(error) => panic!(
            "Arm GNU Toolchain is required to build the NANO-RX C ABI demo: failed to run '{tool:?}' while {what}: {error}. Install the Arm GNU Toolchain (16.2.Rel1) and put arm-none-eabi-gcc/arm-none-eabi-ar on PATH, or set ARM_NONE_EABI_GCC and ARM_NONE_EABI_AR to their full paths."
        ),
    }
}

/// Compiles the C ABI demo sources and archives them into a static library.
///
/// The archive is linked into every firmware binary, but without
/// `--whole-archive` the linker pulls its single object only into images that
/// reference the C demo entry point (`qemu-capi`). The other images are
/// unaffected by the C archive.
fn build_c_demo(manifest: &Path, out: &Path) {
    let csrc = manifest.join("csrc");
    let include = manifest.join("../include");
    let gcc = tool_from_env("ARM_NONE_EABI_GCC", "arm-none-eabi-gcc");
    let ar = tool_from_env("ARM_NONE_EABI_AR", "arm-none-eabi-ar");

    let sources = [csrc.join("qemu_capi_demo.c")];
    let mut objects = Vec::new();

    for source in &sources {
        println!("cargo:rerun-if-changed={}", source.display());
        let stem = source
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("C source has a UTF-8 file stem");
        let object = out.join(format!("{stem}.o"));
        let args = vec![
            OsString::from("-std=c11"),
            OsString::from("-mcpu=cortex-m4"),
            OsString::from("-mthumb"),
            OsString::from("-mfloat-abi=hard"),
            OsString::from("-mfpu=fpv4-sp-d16"),
            OsString::from("-ffreestanding"),
            OsString::from("-fno-builtin"),
            OsString::from("-fno-common"),
            OsString::from("-fno-stack-protector"),
            OsString::from("-fno-unwind-tables"),
            OsString::from("-fno-asynchronous-unwind-tables"),
            OsString::from("-fdata-sections"),
            OsString::from("-ffunction-sections"),
            OsString::from("-Os"),
            OsString::from("-Wall"),
            OsString::from("-Wextra"),
            OsString::from("-Werror"),
            OsString::from("-I"),
            include.as_os_str().to_os_string(),
            OsString::from("-c"),
            source.as_os_str().to_os_string(),
            OsString::from("-o"),
            object.as_os_str().to_os_string(),
        ];
        let output = run_tool(&gcc, &args, "compiling firmware/csrc/qemu_capi_demo.c");
        if !output.status.success() {
            panic!(
                "C compilation failed for {} with {gcc:?}:\n{}{}",
                source.display(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        objects.push(object);
    }

    let archive = out.join("libnano_rx_capi_demo.a");
    let mut ar_args = vec![OsString::from("crs"), archive.as_os_str().to_os_string()];
    ar_args.extend(
        objects
            .iter()
            .map(|object| object.as_os_str().to_os_string()),
    );
    let output = run_tool(&ar, &ar_args, "archiving the C ABI demo");
    if !output.status.success() {
        panic!(
            "C archiving failed with {ar:?}:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    println!(
        "cargo:rerun-if-changed={}",
        include.join("nano_rx.h").display()
    );
    println!("cargo:rerun-if-env-changed=ARM_NONE_EABI_GCC");
    println!("cargo:rerun-if-env-changed=ARM_NONE_EABI_AR");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=nano_rx_capi_demo");
}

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

    // Host workspace builds see an empty firmware library and do not need the
    // Arm C toolchain. Bare-metal target builds compile and link the C demo
    // only when the optional `capi` feature is enabled; builds without it do
    // not need the Arm C toolchain and contain no C demo object or C ABI code.
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm")
        && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none")
        && env::var_os("CARGO_FEATURE_CAPI").is_some()
    {
        build_c_demo(&manifest, &out);
    }
}
