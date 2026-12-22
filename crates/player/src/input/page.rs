//! The page's face of the input rules. The page has its own instance of the
//! player module, so these calls never wait for the worker that runs the game.
//! Structured values cross as JSON.
use super::MenuQueue;
use crate::{JsResult, err};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
#[derive(Default)]
pub struct InputRules {
    menu: MenuQueue,
}
#[wasm_bindgen]
impl InputRules {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }
    #[wasm_bindgen(js_name = menuInput)]
    pub fn menu_input(&mut self, name: &str, value: &str) -> JsResult<()> {
        self.menu.input(name, serde_json::from_str(value).map_err(err)?);
        Ok(())
    }
    #[wasm_bindgen(js_name = menuEvent)]
    pub fn menu_event(&mut self, event: &str) -> JsResult<()> {
        self.menu.event(serde_json::from_str(event).map_err(err)?);
        Ok(())
    }
    #[wasm_bindgen(js_name = clearMenu)]
    pub fn clear_menu(&mut self) {
        self.menu.clear();
    }
    /// Drop device state and one-shot actions, but keep the interface's
    /// queued records. A run boundary calls `clearMenu` first.
    pub fn reset(&mut self) {
        self.menu.reset();
    }
    /// The interface's queued pulse as JSON, or nothing.
    #[wasm_bindgen(js_name = offerMenu)]
    pub fn offer_menu(&self) -> JsResult<Option<String>> {
        self.menu.offer().map(serde_json::to_string).transpose().map_err(err)
    }
}
