#![no_std]
#![cfg(target_os = "none")]
//! Shared boot support for the QEMU MPS2 AN386 firmware.
//!
//! The library is compiled only for bare-metal targets; host workspace builds
//! see an empty crate.

#[cfg(feature = "blackbox")]
pub mod blackbox_app;
pub mod boot;
pub mod preempt_test;
#[cfg(feature = "robot")]
pub mod robot_app;
#[cfg(feature = "shell")]
pub mod uart_rx;
#[cfg(feature = "usb-storage")]
pub mod usb_app;
