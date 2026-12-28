//! Command-line front end for creating the simulated USB stick image.
//!
//! Usage: `usb-image <path> [size_kib]` (default size: 1024 KiB).

use std::path::PathBuf;

use usb_image::{create_image, parse_size_kib, DEFAULT_SIZE_KIB, MAX_SIZE_KIB, MIN_SIZE_KIB};

fn print_usage(program: &str) {
    eprintln!("Usage: {program} <image-path> [size_kib]");
    eprintln!(
        "Creates a blank FAT image (default {DEFAULT_SIZE_KIB} KiB, range {MIN_SIZE_KIB}..={MAX_SIZE_KIB})."
    );
    eprintln!("Use it as nano-rx-usb.img next to QEMU for the simulated USB stick.");
}

fn main() {
    let mut args = std::env::args();
    let program = args.next().unwrap_or_else(|| "usb-image".to_string());
    let Some(path_arg) = args.next() else {
        print_usage(&program);
        std::process::exit(2);
    };
    if path_arg == "-h" || path_arg == "--help" {
        print_usage(&program);
        return;
    }
    let size_kib = match args.next() {
        Some(value) => match parse_size_kib(&value) {
            Ok(size) => size,
            Err(message) => {
                eprintln!("error: {message}");
                std::process::exit(2);
            }
        },
        None => DEFAULT_SIZE_KIB,
    };
    if args.next().is_some() {
        print_usage(&program);
        std::process::exit(2);
    }

    let path = PathBuf::from(path_arg);
    match create_image(&path, size_kib) {
        Ok(size_bytes) => {
            println!(
                "Created {} ({} bytes, {} KiB) as a blank FAT image.",
                path.display(),
                size_bytes,
                size_kib
            );
        }
        Err(message) => {
            eprintln!("error: {message}");
            std::process::exit(1);
        }
    }
}
