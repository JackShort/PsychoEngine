//! Faults of a scene that its pictures hide: things that stand in each other.
//! It knows nothing of recipes or projects, only shapes in places.
pub mod effort;
pub mod fit;
mod flicker;
mod grain;
mod lamp;
pub mod pairs;
pub mod rays;
pub mod shape;
pub mod stand;
#[cfg(test)]
mod tests;

pub use effort::{HEAVY, PAIRS, TRIANGLES, weigh};
pub use fit::{Side, outside};
pub use grain::grain;
pub use lamp::{Lamp, lamp};
pub use flicker::{Flicker, TooMany, flicker};
pub use pairs::{Cross, Placed, close, cross, crossing, swallowed};
pub use rays::Rays;
pub use shape::Shape;
pub use stand::{Stand, gap, stand};
