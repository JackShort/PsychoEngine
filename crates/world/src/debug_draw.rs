//! Carrier for presentation-only debug primitives.
//!
//! A gameplay step may return `debug`. The simulation keeps that value exactly
//! as returned, for a renderer to read, and never looks inside it. It is not
//! serialized, so it is absent from state digests, saves, recordings and the
//! ledger, and it compares equal to any other layer, so it cannot make two
//! states differ. Whether a renderer draws it is invisible to the script.
use serde_json::Value;
use std::{fmt, sync::Arc};

#[derive(Clone, Default)]
pub struct Layer(Option<Arc<Value>>);
impl Layer {
    /// Replace the layer with this tick's value. `None` or `null` clears it.
    pub fn set(&mut self, value: Option<Value>) {
        self.0 = value.filter(|v| !v.is_null()).map(Arc::new);
    }
    /// The value as the script returned it. A renderer that caches by
    /// `Arc::ptr_eq` should keep its clone, so the address cannot be reused.
    pub fn shared(&self) -> Option<&Arc<Value>> {
        self.0.as_ref()
    }
}
impl PartialEq for Layer {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Layer {}
impl fmt::Debug for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() { "Layer(set)" } else { "Layer(empty)" })
    }
}
