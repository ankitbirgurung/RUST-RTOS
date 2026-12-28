#![no_std]
#![cfg(target_os = "none")]
//! Shared boot support for the QEMU MPS2 AN386 firmware.
//!
//! The library is compiled only for bare-metal targets; host workspace builds
//! see an empty crate.

pub mod boot;
pub mod preempt_test;
pub mod robot_app;
pub mod uart_rx;
