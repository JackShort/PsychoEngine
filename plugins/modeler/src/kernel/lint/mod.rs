//! Faults of a scene that its pictures hide: things that stand in each other.
//! It knows nothing of recipes or projects, only shapes in places.
pub mod effort;
pub mod flicker;
pub mod pairs;
pub mod shape;
pub mod stand;
#[cfg(test)]
mod tests;

pub use effort::{HEAVY, PAIRS, TRIANGLES, weigh};
pub use flicker::{Flicker, TooMany, flicker};
pub use pairs::{Cross, Placed, close, cross, swallowed};
pub use shape::Shape;
pub use stand::{Stand, gap, stand};
