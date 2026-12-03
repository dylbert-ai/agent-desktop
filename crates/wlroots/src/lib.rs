//! wlroots-style Wayland backend: window list/focus, keyboard, pointer.
//!
//! Uses only standard protocols that labwc, sway and river expose:
//! `zwlr_foreign_toplevel_manager_v1`, `zwp_virtual_keyboard_manager_v1`,
//! `zwlr_virtual_pointer_manager_v1` and `zxdg_output_manager_v1`.
//! It never needs root or /dev/uinput.

pub mod keymap;
mod session;
pub mod testwin;
pub mod uinput;

pub use session::{Session, Toplevel, WlrError};
