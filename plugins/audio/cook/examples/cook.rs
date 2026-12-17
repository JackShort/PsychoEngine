//! Native cooking reference. Receives one authoring ABI packet on stdin.
use std::io::{self, Read, Write};
fn main() -> io::Result<()> {
    let mut input = Vec::new();
    io::stdin().take((32 << 20) + 1).read_to_end(&mut input)?;
    io::stdout().write_all(&audio_edit::process(&input))
}
