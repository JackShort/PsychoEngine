//! `pe-fluid-studio`: agents describe smoke, fire or an explosion as a recipe,
//! and it is simulated and drawn on the graphics card.
//!
//! For authoring only. Three parts:
//!
//! - [`doc`], [`recipe`], [`order`], [`mesh`] and [`volume`] are plain data: what a
//!   recipe says, what to do with it, and the smoke that came out as sparse
//!   bricks. They need nothing of the engine and no graphics card.
//! - [`gpu`] and [`worker`], behind the feature `worker`, simulate and draw.
//!   The authoring player runs them (`--tool fluid-studio`). A player that
//!   ships with a game is built without them, and the build checks that.
//! - [`author`], behind the feature `author`, has the commands `fluid.build`
//!   and `fluid.inspect`.
//!
//! ```sh
//! cargo test -p pe-fluid-studio                     # recipes and volumes
//! cargo test -p pe-fluid-studio --features worker   # and the simulator
//! ```
pub mod doc;
pub mod fault;
pub mod mesh;
pub mod order;
pub mod recipe;
pub mod volume;
pub mod resample;
#[cfg(feature = "author")]
pub mod sequence;

#[cfg(feature = "worker")]
pub mod gpu;
#[cfg(feature = "worker")]
pub mod worker;

#[cfg(feature = "author")]
pub mod author;
#[cfg(feature = "author")]
pub use author::register_all;
