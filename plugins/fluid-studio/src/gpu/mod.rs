//! The simulator and the pictures, on the graphics card.
//!
//! Everything runs in compute shaders over storage buffers, so it needs no
//! window, no textures and nothing of the game's renderer.
pub mod device;
pub mod draw;
pub mod ground;
mod multigrid;
pub mod noise;
pub mod solver;

pub use device::Gpu;
