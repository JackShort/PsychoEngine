# PsychoEngine distribution

PsychoEngine v0.1.0 is in local qualification. The [installation guide](install.md) describes the agent setup and the eventual GitHub release assets. A source push to this private repository creates no release or tag.

The maintainer builds and checks every target on a Mac. [Cross builds](cross-build.md) produce one native CLI per target. The shared WebGPU player comes from `scripts/wasm.sh web`. The distribution mode of `scripts/plugin-sdk.py` packages the verified CLI, compiler, player, runtime helpers, agent skill, API descriptions, starter projects and plugin headers. Reference media, Fab downloads, project state and signing credentials stay outside the packages.

A release needs a reviewed public signing key, complete [third-party notices](release-licenses.md), the platform checks, and an explicit publishing decision. The test installers use a separate ephemeral key and a local directory of versioned archives. A fixture cannot fetch a public release. See [independent plugin delivery](../PLUGINS.md) for local registry verification.
