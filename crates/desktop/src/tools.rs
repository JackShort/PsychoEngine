//! Tools that only the authoring player holds (`--tool NAME FOLDER`).
//!
//! A plugin of the engine starts one in a process of its own, so that long
//! work on the graphics card never holds up the engine and can be stopped by
//! ending the process. The tool finds its work in the folder and prints one
//! JSON object a line. No shipped player has any: each is a feature of this
//! crate, and carries the mark that crates/engine/src/desktop.rs looks for.
use crate::bundle::Res;
use render::ComputeDevice;
use std::path::Path;

/// Gets the folder, and the graphics card as the renderer opens it.
pub type Run = fn(&Path, ComputeDevice) -> Res<()>;

const TOOLS: &[(&str, Run)] = &[
    #[cfg(feature = "fluid-studio")]
    (pe_fluid_studio::order::TOOL, pe_fluid_studio::worker::run),
];

pub fn find(name: &str) -> Option<Run> {
    TOOLS.iter().find(|(n, _)| *n == name).map(|t| t.1)
}
