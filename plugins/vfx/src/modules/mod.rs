//! Native VFX custom module compiler (Psychoscript expression subset -> VIR1
//! register bytecode + WGSL) and deterministic fixed-tick VIR1 runtime.

pub mod compiler;
pub mod runtime;

#[cfg(test)]
mod tests;
