//! Models that a simulation breaks. The whole model and its pieces are two parts of one Visual.
//! The simulation says which of them shows and where every piece is.
use glam::Mat4;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The state of a breakable model that a part belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Form {
    /// Shown until the first piece comes off.
    Whole,
    /// Shown from then on. Its asset has one joint for each piece.
    Broken,
}

/// Where the pieces of a broken model are at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Pieces {
    /// Equal numbers of one actor mean equal places. Zero is never used.
    pub version: u64,
    /// One for each joint, in the space of the model. A piece of no size does not show.
    pub joints: Arc<[Mat4]>,
}
impl Pieces {
    /// Whether a part shows while the model is in this state.
    pub fn shows(state: Option<&Self>, form: Option<Form>) -> bool {
        match form {
            None => true,
            Some(Form::Whole) => state.is_none(),
            Some(Form::Broken) => state.is_some(),
        }
    }
}
