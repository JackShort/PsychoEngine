//! Input rules shared by the web and desktop players, so each is written once.
//! The browser page runs them in its own small instance of this module (see
//! `page`), and the desktop player calls them directly. Reading devices and
//! holding the pointer stay in each player.
mod menu;
#[cfg(target_arch = "wasm32")]
mod page;
pub use menu::MenuQueue;
