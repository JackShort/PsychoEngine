//! Proc-macros for PsychoEngine compiled plugin crates.
//!
//! Provides Rust's native compile-time metadata and state-trait generation:
//! - `#[derive(PluginComponent)]`: emits `COMPONENT_NAME`, `COMPONENT_SUMMARY`, and
//!   `component_schema() -> serde_json::Value` from struct definitions, `///` doc comments,
//!   `#[pe(...)]` metadata/bounds, and `#[serde(...)]` rename rules.
//! - `#[derive(PluginState)]`: implements `world::plugin::PluginState` with deterministic
//!   JSON snapshots and panic-free, `wasm32`-compatible restore via `world::parse_json_slice`.

mod component;
mod state;

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

/// Derives PsychoEngine component metadata and a JSON Schema generator.
///
/// Supported attributes:
/// - Struct: `#[pe(name = "...", summary = "...")]`, `#[serde(rename_all = "...")]`, `///` docs.
/// - Field: `#[pe(min = ..., max = ..., name = "...", summary = "...", description = "...", skip)]`,
///   `#[pe(schema = "path::to::function")]` for a type with a schema of its own,
///   `#[serde(rename = "...", skip)]`, `///` docs.
#[proc_macro_derive(PluginComponent, attributes(pe, serde))]
pub fn derive_plugin_component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    component::expand(input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `world::plugin::PluginState` for deterministic plugin runtime state.
///
/// Requires `Self: Clone + serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static`.
#[proc_macro_derive(PluginState)]
pub fn derive_plugin_state(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    state::expand(input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
