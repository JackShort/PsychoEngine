//! A matching gameplay bytecode revision does not imply matching browser bindings.
//! Read the module's structural sections and the generated adapter. Do not
//! instantiate player code or mistake examples in comments for live bindings.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn byte(src: &mut &[u8]) -> Option<u8> {
    let (&b, rest) = src.split_first()?;
    *src = rest;
    Some(b)
}

fn word(src: &mut &[u8]) -> Option<usize> {
    let mut value = 0u32;
    for i in 0..5 {
        let b = byte(src)?;
        if i == 4 && b > 15 {
            return None;
        }
        value |= u32::from(b & 0x7f) << (7 * i);
        if b < 128 {
            return Some(value as usize);
        }
    }
    None
}

fn block<'a>(src: &mut &'a [u8]) -> Option<&'a [u8]> {
    let size = word(src)?;
    let (value, rest) = src.split_at_checked(size)?;
    *src = rest;
    Some(value)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self
            .0
            .split_at_checked(n)
            .context("truncated Wasm section")?;
        self.0 = b;
        Ok(a)
    }
    fn byte(&mut self) -> Result<u8> {
        byte(&mut self.0).context("truncated Wasm byte")
    }
    fn number(&mut self) -> Result<usize> {
        word(&mut self.0).context("invalid Wasm integer")
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        block(&mut self.0).context("invalid Wasm section")
    }
    fn name(&mut self) -> Result<&'a str> {
        Ok(std::str::from_utf8(self.bytes()?)?)
    }
    fn memory(&mut self, shared: bool) -> Result<()> {
        let flags = self.number()?;
        let low = self.number()?;
        let high = if flags & 1 != 0 {
            self.number()?
        } else {
            65536
        };
        ensure!(
            if shared { flags == 3 } else { flags <= 1 } && low <= high && high <= 65536,
            "unexpected Wasm memory for this PE_WEB_THREADS setting"
        );
        Ok(())
    }
}

#[derive(Default)]
struct Client<'a> {
    functions: BTreeMap<&'a str, usize>,
    imports: BTreeSet<(&'a str, &'a str)>,
}

impl<'a> Client<'a> {
    fn read(wasm: &'a [u8], threaded: bool) -> Result<Self> {
        let mut input = Reader(wasm);
        ensure!(input.take(8)? == b"\0asm\x01\0\0\0", "invalid Wasm header");
        let mut result = Self::default();
        let mut types = Vec::new();
        let mut locals = Vec::new();
        let mut imported = 0;
        let mut memory = false;
        let mut seen = [false; 11];
        while !input.0.is_empty() {
            let section = input.byte()? as usize;
            let mut r = Reader(input.bytes()?);
            if !matches!(section, 1 | 2 | 3 | 5 | 7 | 10) {
                continue;
            }
            ensure!(!seen[section], "duplicate Wasm section {section}");
            seen[section] = true;
            let count = r.number()?;
            ensure!(count <= r.0.len(), "invalid Wasm section count");
            match section {
                1 => {
                    for _ in 0..count {
                        ensure!(r.byte()? == 0x60, "unexpected Wasm function type");
                        types.push(r.bytes()?.len());
                        r.bytes()?;
                    }
                }
                2 => {
                    for _ in 0..count {
                        let module = r.name()?;
                        let field = r.name()?;
                        match r.byte()? {
                            0 => {
                                ensure!(r.number()? < types.len(), "invalid Wasm import type");
                                result.imports.insert((module, field));
                                imported += 1;
                            }
                            2 if threaded && !memory && field == "memory" => {
                                result.imports.insert((module, field));
                                r.memory(true)?;
                                memory = true;
                            }
                            _ => bail!(
                                "unexpected Wasm import {module}.{field} for this PE_WEB_THREADS setting"
                            ),
                        }
                    }
                }
                3 => {
                    for _ in 0..count {
                        locals.push(
                            *types
                                .get(r.number()?)
                                .context("invalid Wasm function type")?,
                        );
                    }
                }
                5 => {
                    ensure!(
                        !threaded && !memory && count == 1,
                        "unexpected local Wasm memory"
                    );
                    r.memory(false)?;
                    memory = true;
                }
                7 => {
                    let mut names = BTreeSet::new();
                    let mut has_memory = false;
                    for _ in 0..count {
                        let name = r.name()?;
                        let kind = r.byte()?;
                        let index = r.number()?;
                        ensure!(
                            kind <= 4 && names.insert(name),
                            "invalid or duplicate Wasm export {name}"
                        );
                        if kind == 0 {
                            // Bindings must come from this player, not re-exported host functions.
                            let arity = index
                                .checked_sub(imported)
                                .and_then(|i| locals.get(i))
                                .with_context(|| format!("invalid Wasm function export {name}"))?;
                            result.functions.insert(name, *arity);
                        } else if kind == 2 && name == "memory" && index == 0 {
                            has_memory = true;
                        }
                    }
                    ensure!(memory && has_memory, "missing Wasm memory export");
                }
                10 => {
                    ensure!(
                        seen[7] && count == locals.len() && count != 0,
                        "invalid Wasm code count"
                    );
                    // Function bodies are opaque. Skip each length-delimited body without copying it.
                    for _ in 0..count {
                        ensure!(!r.bytes()?.is_empty(), "empty Wasm body");
                    }
                }
                _ => unreachable!(),
            }
            ensure!(r.0.is_empty(), "trailing data in Wasm section {section}");
        }
        ensure!(seen[10], "missing Wasm code section");
        Ok(result)
    }
}

// The bootstrap module runs before the game and may not import even memory.
pub(super) fn transfer_client(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= 1_048_576, "oversized transfer.wasm");
    let reader = Client::read(bytes, false)
        .map_err(|why| anyhow::anyhow!("transfer.wasm: {why}"))?;
    ensure!(reader.imports.is_empty(), "transfer.wasm requires host imports");
    for (name, inputs) in [
        ("pe_transfer_prepare", 2),
        ("pe_transfer_unpack", 0),
        ("pe_transfer_release", 0),
    ] {
        ensure!(reader.functions.get(name) == Some(&inputs), "incompatible transfer.wasm export {name}");
    }
    Ok(())
}

pub(super) fn needs_transfer(source: &[u8]) -> bool {
    tokens(source).windows(2).any(|pair| pair[0] == b"bindTransfer" && pair[1] == b"(")
}

// The generated adapter is ES module source. Read its declarations and calls,
// never documentation, strings, templates, or comments containing example code.
fn tokens(mut js: &[u8]) -> Vec<&[u8]> {
    let mut result = Vec::new();
    while let Some((&b, rest)) = js.split_first() {
        if b.is_ascii_whitespace() {
            js = rest;
            continue;
        }
        if js.starts_with(b"//") {
            js = &js[js
                .iter()
                .position(|&c| c == b'\n' || c == b'\r')
                .unwrap_or(js.len())..];
            continue;
        }
        if js.starts_with(b"/*") {
            js = &js[js[2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(js.len(), |p| p + 4)..];
            continue;
        }
        if matches!(b, b'\'' | b'"' | b'`') {
            let literal = js;
            js = rest;
            while let Some((&c, tail)) = js.split_first() {
                js = if c == b'\\' && !tail.is_empty() {
                    &tail[1..]
                } else {
                    tail
                };
                if c == b {
                    break;
                }
            }
            // Keep the quoted module key as one token, never as executable text.
            result.push(&literal[..literal.len() - js.len()]);
            continue;
        }
        let n = js
            .iter()
            .take_while(|&&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$')
            .count()
            .max(1);
        result.push(&js[..n]);
        js = &js[n..];
    }
    result
}

#[derive(Default)]
struct Adapter<'a> {
    classes: BTreeSet<&'a str>,
    functions: BTreeSet<&'a str>,
    imports: BTreeSet<(&'a str, &'a str)>,
    modules: BTreeMap<&'a str, &'a str>,
    calls: BTreeMap<&'a str, usize>,
    stack: bool,
    frame_feedback: bool,
}

impl<'a> Adapter<'a> {
    fn read(js: &'a [u8]) -> Result<Self> {
        let mut a = Self::default();
        let mut depth = 0usize;
        let mut import_table = false;
        let mut object = None;
        let mut frame_clock = false;
        let tokens = tokens(js);
        for (pos, t) in tokens.windows(5).enumerate() {
            if depth == 1
                && frame_clock
                && t[0] == b"feedback"
                && matches!(
                    &tokens[pos + 1..],
                    [b"(", _, b",", _, b",", _, b")", b"{", ..]
                )
            {
                a.frame_feedback = true;
            }
            if depth == 0 {
                frame_clock = t[0] == b"{"
                    && pos >= 3
                    && tokens[pos - 3..pos] == [b"export".as_slice(), b"class", b"WebFrameClock"];
                if t[0] == b"export" && (pos == 0 || matches!(tokens[pos - 1], b"}" | b";")) {
                    if t[1] == b"class" && t[3] == b"{" {
                        a.classes.insert(std::str::from_utf8(t[2])?);
                    }
                    if t[1] == b"function" && t[3] == b"(" {
                        a.functions.insert(std::str::from_utf8(t[2])?);
                    }
                    if t[1] == b"{" && t[2] == b"initSync" {
                        a.functions.insert("initSync");
                    }
                }
                if t[0] == b"function" {
                    import_table = t[1] == b"__wbg_get_imports";
                }
            }
            // wasm-bindgen builds local objects, then returns the table of
            // module names. A field in another object cannot resolve an import.
            if import_table && depth == 1 {
                if t[0] == b"const" && t[2] == b"=" && t[3] == b"{" {
                    object = Some(std::str::from_utf8(t[1])?);
                } else if t[0] == b"return" && t[1] == b"{" {
                    object = None;
                }
            }
            if import_table && depth == 2 && t[1] == b":" {
                if let Some(table) = object {
                    if (t[2] == b"function" && t[3] == b"(")
                        || (t[0] == b"memory" && t[2] == b"memory")
                    {
                        a.imports.insert((table, std::str::from_utf8(t[0])?));
                    }
                } else if let [b'"', module @ .., b'"'] | [b'\'', module @ .., b'\''] = t[0] {
                    a.modules
                        .insert(std::str::from_utf8(module)?, std::str::from_utf8(t[2])?);
                }
            }
            if t[0] == b"wasm" && t[1] == b"." && t[3] == b"(" {
                let name = std::str::from_utf8(t[2])?;
                let mut level = 0usize;
                let mut arity = usize::from(t[4] != b")");
                // wasm-bindgen uses a return pointer on targets without multivalue.
                // Count each direct generated call, including its nested expressions.
                for &word in &tokens[pos + 4..] {
                    match word {
                        b")" if level == 0 => break,
                        b"(" | b"[" | b"{" => level += 1,
                        b")" | b"]" | b"}" => {
                            level = level.checked_sub(1).context("invalid player.js call")?
                        }
                        b"," if level == 0 => arity += 1,
                        _ => (),
                    }
                }
                if let Some(prior) = a.calls.insert(name, arity) {
                    ensure!(
                        prior == arity,
                        "player.js calls {name} with conflicting argument counts"
                    );
                }
                if t[2] == b"__wbindgen_start" && t[4] == b"thread_stack_size" {
                    a.stack = true;
                }
            }
            match t[0] {
                b"{" => depth += 1,
                b"}" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        import_table = false;
                        object = None;
                    }
                }
                _ => (),
            }
        }
        Ok(a)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Surface {
    Arcade,
    Spatial,
    Planar,
}

fn check_modules(
    files: &BTreeMap<String, Vec<u8>>,
    adapter: &Adapter<'_>,
    client: &Client<'_>,
    mode: Option<Surface>,
) -> Result<()> {
    if files.get("runtime.mjs").is_some_and(|src| needs_transfer(src)) {
        ensure!(files.get("transfer.mjs").is_some_and(|src| needs_transfer(src)), "missing transfer.mjs binding");
        transfer_client(files.get("transfer.wasm").context("missing transfer.wasm")?)?;
    }
    let mut sources = BTreeMap::new();
    if let Some(worker) = files.get("runtime.mjs") {
        let code = std::str::from_utf8(worker)?;
        if code.contains("const transferPolicy=") {
            let required = art::transfer::declaration();
            ensure!(code.lines().any(|line| line == required), "runtime.mjs transfer policy is stale");
        }
    }
    // Pair each capability with the module that consumes it. A smaller
    // player with no corresponding caller need not implement that feature.
    for (module, used, binding, required) in [
        (
            "runtime.mjs",
            ".pe_worker_plan(",
            "function pe_worker_plan(",
            "pe_worker_plan",
        ),
        (
            "runtime.mjs",
            ".pe_stream_capacity(",
            "function pe_stream_capacity(",
            "pe_stream_capacity",
        ),
        (
            "levels.mjs",
            ".pe_level_quote(",
            "function pe_level_quote(",
            "pe_level_quote",
        ),
        (
            "levels.mjs",
            ".StreamArchive(",
            "class StreamArchive ",
            "streamarchive_bundle",
        ),
        (
            "levels.mjs",
            ".cellArchive(",
            "class Renderer ",
            "renderer_cellArchive",
        ),
        (
            "levels.mjs",
            ".cellReceive(",
            "class Renderer ",
            "renderer_cellReceive",
        ),
        (
            "levels.mjs",
            ".cellRestore(",
            "class Renderer ",
            "renderer_cellRestore",
        ),
        (
            "presentation.mjs",
            ".StreamBook(",
            "class StreamBook ",
            "streambook_new",
        ),
        (
            "levels.mjs",
            ".StreamBook(",
            "class StreamBook ",
            "streambook_cell",
        ),
        (
            "runtime.mjs",
            "book.reclaim(",
            "class StreamBook ",
            "streambook_reclaim",
        ),
        (
            "runtime.mjs",
            "book.withdraw(",
            "class StreamBook ",
            "streambook_withdraw",
        ),
        (
            "presentation.mjs",
            ".WebFrameClock(",
            "class WebFrameClock ",
            "webframeclock_begin",
        ),
        (
            "runtime.mjs",
            "frameClock.feedback(",
            "class WebFrameClock ",
            "webframeclock_feedback",
        ),
        (
            "resolution.mjs",
            ".pe_display_settings(",
            "function pe_display_settings(",
            "pe_display_settings",
        ),
        (
            "resolution.mjs",
            ".pe_display_catalog(",
            "function pe_display_catalog(",
            "pe_display_catalog",
        ),
        (
            "presentation.mjs",
            ".pe_display_catalog(",
            "function pe_display_catalog(",
            "pe_display_catalog",
        ),
        (
            "resolution.mjs",
            ".pe_display_grid(",
            "function pe_display_grid(",
            "pe_display_grid",
        ),
        (
            "platform.mjs",
            ".GpuPolicy",
            "class GpuPolicy ",
            "gpupolicy_delay",
        ),
        (
            "audio.mjs",
            ".SoundPlayer",
            "class SoundPlayer ",
            "soundplayer_render",
        ),
    ] {
        if mode == Some(Surface::Arcade) && matches!(module, "platform.mjs" | "resolution.mjs") {
            continue;
        }
        let Some(source) = files.get(module) else {
            continue;
        };
        let body = sources.entry(module).or_insert_with(|| tokens(source));
        let site = tokens(used.as_bytes());
        if !body
            .windows(site.len())
            .any(|window| window == site.as_slice())
        {
            continue;
        }
        if required == "webframeclock_feedback" {
            ensure!(
                adapter.frame_feedback,
                "player.js lacks WebFrameClock.feedback(game, refresh, all) used by {module}"
            );
            ensure!(
                files.get("presentation.mjs").is_some_and(|wrapper| {
                    let method = tokens(b"this.clock.feedback(");
                    tokens(wrapper).windows(method.len()).any(|w| w == method)
                }),
                "presentation.mjs does not call WebFrameClock.feedback used by {module}"
            );
        }
        let declared = match binding.strip_prefix("class ") {
            Some(class) => adapter.classes.contains(class.trim()),
            None => adapter.functions.contains(required),
        };
        ensure!(
            declared,
            "player.js lacks the {required} binding used by {module}"
        );
        ensure!(
            client.functions.contains_key(required),
            "player_bg.wasm lacks {required} used by {module}"
        );
        ensure!(
            adapter.calls.contains_key(required),
            "player.js does not invoke {required} used by {module}"
        );
    }
    Ok(())
}

// Entry points used by every player shell. The plugin registry, network,
// cinema, optional authoring/debug symbols and the script roster may differ.
const CORE: &[&str] = &[
    "game_new",
    "game_tick",
    "game_advance",
    "game_controls",
    "inputrules_new",
    "gpupolicy_delay",
    "webframeclock_new",
    "webframeclock_input_tick",
    "pe_display_settings",
    "pe_display_catalog",
    "pe_level_tick",
    "pe_stream_pages",
    "soundplayer_new",
    "soundplayer_control",
    "soundplayer_render",
    "soundplayer_words",
    "soundplayer_bind",
];
const PORTABLE: &[&str] = &["pe_display_grid", "webdisplayscale_size"];
const THREADS: &[&str] = &[
    "pe_cpu_run",
    "pe_prepare_run",
    "pe_page_run",
    "pe_discard_run",
    "pe_worker_plan",
];

fn check(files: &BTreeMap<String, Vec<u8>>, threaded: bool, mode: Option<Surface>) -> Result<()> {
    let wasm = files
        .get("player_bg.wasm")
        .context("missing player_bg.wasm")?;
    let js = files.get("player.js").context("missing player.js")?;
    let client =
        Client::read(wasm, threaded).map_err(|why| anyhow::anyhow!("player_bg.wasm: {why}"))?;
    let adapter = Adapter::read(js)?;
    // Check the supplied generated glue, including every direct Wasm call
    // and each imported host function. Other plugins can be absent on both sides.
    for (name, arity) in &adapter.calls {
        let expected = client
            .functions
            .get(name)
            .with_context(|| format!("player.js calls {name}, missing from player_bg.wasm"))?;
        ensure!(
            expected == arity,
            "player.js passes {arity} arguments to player_bg.wasm function {name}, expected {expected}"
        );
    }
    for &(module, name) in &client.imports {
        let table = adapter
            .modules
            .get(module)
            .with_context(|| format!("player.js lacks Wasm import module {module}"))?;
        ensure!(
            adapter.imports.contains(&(*table, name)),
            "player.js lacks Wasm import {module}.{name}"
        );
    }
    check_modules(files, &adapter, &client, mode)?;
    ensure!(
        adapter.stack == threaded,
        "player.js thread mode differs from PE_WEB_THREADS"
    );
    let Some(mode) = mode else { return Ok(()) };
    ensure!(
        adapter.functions.contains("initSync"),
        "player.js lacks initSync"
    );
    let mut needed = CORE.to_vec();
    let mut classes = vec![
        "Game",
        "GpuPolicy",
        "InputRules",
        "WebFrameClock",
        "SoundPlayer",
    ];
    if threaded {
        needed.extend_from_slice(THREADS);
        classes.push("PendingTick");
        ensure!(
            client.functions.contains_key("__wbindgen_thread_destroy"),
            "player_bg.wasm lacks thread teardown"
        );
    }
    {
        let portable = mode != Surface::Arcade;
        let planar = mode == Surface::Planar;
        if portable {
            needed.extend_from_slice(PORTABLE);
            classes.push("WebDisplayScale");
            needed.push(if planar {
                "planarrenderer_interface_load"
            } else {
                "renderer_interface_load"
            });
        } else {
            needed.push("inputrules_surfaceIntent");
        }
        if planar {
            classes.push("PlanarRenderer");
            needed.push("planarrenderer_draw");
        } else {
            classes.push("Renderer");
            needed.push("renderer_draw");
        }
    }
    for name in &needed {
        ensure!(
            client.functions.contains_key(name),
            "player_bg.wasm lacks {name}"
        );
    }
    for class in classes {
        ensure!(
            adapter.classes.contains(class),
            "player.js lacks exported class {class}"
        );
    }
    for name in needed {
        ensure!(
            adapter.calls.contains_key(name),
            "player.js lacks binding for {name}"
        );
        if name.starts_with("pe_") {
            ensure!(
                adapter.functions.contains(name),
                "player.js lacks exported function {name}"
            );
        }
    }
    Ok(())
}

pub(super) fn verify(
    files: &BTreeMap<String, Vec<u8>>,
    dir: &Path,
    threaded: bool,
    mode: Option<Surface>,
) -> Result<()> {
    check(files, threaded, mode).map_err(|why| {
        let command = if threaded { "PE_WEB_THREADS=1 scripts/wasm.sh web" } else { "scripts/wasm.sh web" };
        anyhow::anyhow!("incompatible browser player in {}: {why}. Rebuild player.js and player_bg.wasm together with {command} or regenerate the custom player with this engine and matching PE_WEB_THREADS",dir.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> BTreeMap<String, Vec<u8>> {
        // A function export, plus a same-shaped global, in a short section.
        let mut bytes =
            b"\0asm\x01\0\0\0\x01\x05\x01\x60\x01\x7f\0\x03\x02\x01\0\x05\x03\x01\0\x01".to_vec();
        bytes.extend(b"\x06\x06\x01\x7f\0\x41\0\x0b");
        let mut entries = vec![3];
        entries.extend(b"\x06memory\x02\0");
        for (kind, name) in [(0, "pe_worker_plan"), (3, "pe_display_grid")] {
            entries.push(name.len() as u8);
            entries.extend_from_slice(name.as_bytes());
            entries.extend_from_slice(&[kind, 0]);
        }
        bytes.extend_from_slice(&[7, entries.len() as u8]);
        bytes.extend(entries);
        bytes.extend(b"\x0a\x04\x01\x02\x00\x0b");
        BTreeMap::from([
            ("player_bg.wasm".into(), bytes),
            (
                "player.js".into(),
                b"export function pe_worker_plan(n){return wasm.pe_worker_plan(n)}".to_vec(),
            ),
            ("runtime.mjs".into(), b"stream.e.pe_worker_plan(n)".to_vec()),
        ])
    }

    #[test]
    fn feedback_requires_the_clock_method_and_its_own_wasm_binding() {
        let mut files = BTreeMap::from([
            (
                "runtime.mjs".into(),
                b"frameClock.feedback(g,refresh,all)".to_vec(),
            ),
            (
                "presentation.mjs".into(),
                b"this.clock.feedback(game, refresh, all)".to_vec(),
            ),
        ]);
        let mut client = Client::default();
        let glue = Adapter::read(b"export class WebFrameClock { feedback(g,r,a) { wasm.webframeclock_feedback(out,clock,g,r,a); } }").unwrap();
        let stale = Adapter::read(b"export class WebFrameClock {} export class WebCadence { feedback(g,r,a) { wasm.webframeclock_feedback(out,clock,g,r,a); } }").unwrap();
        assert!(check_modules(&files, &glue, &client, None).is_err());
        client.functions.insert("webframeclock_feedback", 5);
        check_modules(&files, &glue, &client, None).unwrap();
        assert!(check_modules(&files, &stale, &client, None).is_err());
        files.remove("presentation.mjs");
        assert!(check_modules(&files, &glue, &client, None).is_err());
        files.insert(
            "runtime.mjs".into(),
            b"// frameClock.feedback(g,refresh,all)".to_vec(),
        );
        check_modules(&files, &stale, &Client::default(), None).unwrap();
    }

    #[test]
    fn bootstrap_reader_requires_private_memory_and_a_matched_binding() {
        let mut files = fixture();
        files.insert("runtime.mjs".into(), b"binding.bindTransfer(mod)".to_vec());
        assert!(check(&files, false, None).is_err());
        files.insert("transfer.mjs".into(), b"export function bindTransfer(mod){}".to_vec());
        assert!(check(&files, false, None).is_err());
        let mut wasm = b"\0asm\x01\0\0\0\x01\x0e\x03\x60\x02\x7f\x7f\x01\x7f\x60\x00\x01\x7f\x60\0\0".to_vec();
        wasm.extend(b"\x03\x04\x03\0\x01\x02\x05\x03\x01\0\x01\x07");
        let mut exports = b"\x04\x06memory\x02\0".to_vec();
        for (i, name) in ["pe_transfer_prepare", "pe_transfer_unpack", "pe_transfer_release"].iter().enumerate() {
            put(&mut exports, name.as_bytes());
            exports.extend([0, i as u8]);
        }
        put(&mut wasm, &exports);
        wasm.push(10);
        let mut code = vec![3];
        for _ in 0..2 {
            put(&mut code, b"\0\x41\0\x0b");
        }
        put(&mut code, b"\0\x0b");
        put(&mut wasm, &code);
        files.insert("transfer.wasm".into(), wasm);
        check(&files, false, None).unwrap();
        files.get_mut("transfer.wasm").unwrap()[27] = 1;
        assert!(check(&files, false, None).is_err());
        assert!(transfer_client(&files["player_bg.wasm"]).is_err());
        assert!(transfer_client(&vec![0; 1_048_577]).is_err());
    }

    #[test]
    fn disallow_a_stale_bootstrap_transfer_table() {
        let mut files = fixture();
        let current = art::transfer::declaration();
        files.insert("runtime.mjs".into(), current.as_bytes().to_vec());
        check(&files, false, None).unwrap();
        files.insert("runtime.mjs".into(), current.replace("403", "405").into_bytes());
        assert!(check(&files, false, None).unwrap_err().to_string().contains("transfer policy"));
    }

    #[test]
    fn compatible_subset_and_missing_or_stale_glue() {
        let mut files = fixture();
        check(&files, false, None).unwrap();
        files.insert("player.js".into(), b"export {}".to_vec());
        let msg = verify(&files, Path::new("target/client-threaded"), true, None)
            .unwrap_err()
            .to_string();
        assert!(msg.contains("player_bg.wasm") && msg.contains("PE_WEB_THREADS=1"));
        let missing = check(&files, false, None).unwrap_err().to_string();
        assert!(missing.contains("player.js") && missing.contains("pe_worker_plan"));
        files.insert(
            "player.js".into(),
            b"export function pe_worker_plan(n){wasm.removed(n)}".to_vec(),
        );
        assert!(
            check(&files, false, None)
                .unwrap_err()
                .to_string()
                .contains("removed")
        );
    }

    #[test]
    fn old_display_settings_cannot_supply_the_new_catalog() {
        let mut files = fixture();
        files.insert(
            "resolution.mjs".into(),
            b"Policy.pe_display_catalog()".to_vec(),
        );
        files
            .get_mut("player.js")
            .unwrap()
            .extend_from_slice(b"\nexport function pe_display_settings() {}");
        let message = check(&files, false, None).unwrap_err().to_string();
        assert!(message.contains("player.js") && message.contains("pe_display_catalog"));
        files
            .get_mut("player.js")
            .unwrap()
            .extend_from_slice(b"\nexport function pe_display_catalog() {}");
        let message = check(&files, false, None).unwrap_err().to_string();
        assert!(message.contains("player_bg.wasm") && message.contains("pe_display_catalog"));
    }

    #[test]
    fn rejects_data_markers_and_malformed_or_nonfunction_exports() {
        let mut files = fixture();
        files.insert(
            "resolution.mjs".into(),
            b"Policy.pe_display_grid()".to_vec(),
        );
        files
            .get_mut("player.js")
            .unwrap()
            .extend_from_slice(b"\nexport function pe_display_grid() {}");
        assert!(
            check(&files, false, None)
                .unwrap_err()
                .to_string()
                .contains("player_bg.wasm lacks pe_display_grid")
        );
        let bytes = files.get_mut("player_bg.wasm").unwrap();
        let section = 32;
        assert_eq!(bytes[section], 7);
        bytes[section] = 0;
        assert!(Client::read(bytes, false).is_err());
        bytes[section] = 7;
        for end in 0..bytes.len() {
            assert!(Client::read(&bytes[..end], false).is_err());
        }
        bytes.extend_from_slice(&[0, 255, 255, 255, 255, 16]);
        assert!(Client::read(bytes, false).is_err());
    }

    #[test]
    fn comments_and_unrelated_modules_do_not_add_browser_features() {
        let mut files = fixture();
        files.insert(
            "resolution.mjs".into(),
            br#"// Policy.pe_display_grid()
            /* Policy.pe_display_catalog() */
            const example = "Policy.pe_display_settings()";"#
                .to_vec(),
        );
        files.get_mut("player.js").unwrap().extend_from_slice(
            b"
// wasm.absent()
",
        );
        check(&files, false, None).unwrap();
        files.insert(
            "player.js".into(),
            b"/* export function pe_worker_plan(n){return wasm.pe_worker_plan(n)} */".to_vec(),
        );
        assert!(check(&files, false, None).is_err());
    }

    fn validate(wasm: &[u8], js: &[u8], threaded: bool, flags: Option<(bool, bool)>) -> Result<()> {
        let files = BTreeMap::from([
            ("player_bg.wasm".into(), wasm.to_vec()),
            ("player.js".into(), js.to_vec()),
        ]);
        let mode = match flags {
            Some((true, true)) => Surface::Planar,
            Some((true, false)) => Surface::Spatial,
            _ => Surface::Arcade,
        };
        check(&files, threaded, Some(mode))
    }

    fn put(out: &mut Vec<u8>, part: &[u8]) {
        let mut n = part.len();
        while n >= 128 {
            out.push((n as u8) | 128);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend(part);
    }

    // Use a void body and an optional thread-start entry point. No gameplay
    // script, plugin, verification names or UI exports are needed by arcade.
    fn complete_player(threaded: bool, portable: bool, planar: bool) -> (Vec<u8>, String) {
        let mut wasm = b"\0asm\x01\0\0\0\x01\x08\x02\x60\0\0\x60\x01\x7f\0".to_vec();
        if threaded {
            wasm.extend(b"\x02\x10\x01\x03env\x06memory\x02\x03\x01\x02");
        }
        wasm.extend(b"\x03\x03\x02\0\x01");
        if !threaded {
            wasm.extend(b"\x05\x03\x01\0\x01");
        }
        let mut api = CORE.to_vec();
        let mut types = vec![
            "Game",
            "GpuPolicy",
            "InputRules",
            "WebFrameClock",
            "SoundPlayer",
        ];
        if portable {
            api.extend_from_slice(PORTABLE);
            api.push(if planar {
                "planarrenderer_interface_load"
            } else {
                "renderer_interface_load"
            });
            types.push("WebDisplayScale");
        } else {
            api.push("inputrules_surfaceIntent");
        }
        if planar {
            types.push("PlanarRenderer");
            api.push("planarrenderer_draw");
        } else {
            types.push("Renderer");
            api.push("renderer_draw");
        }
        if threaded {
            types.push("PendingTick");
            api.extend_from_slice(THREADS);
            api.push("__wbindgen_thread_destroy");
        }
        let mut js = String::from("export function initSync() {");
        if threaded {
            js.push_str("wasm.__wbindgen_start(thread_stack_size);");
        }
        js.push('}');
        if threaded {
            js.push_str(r#"function __wbg_get_imports(memory){const imp={memory:memory};return {"env":imp};}"#);
        }
        for class in types {
            js.push_str(&format!("export class {class} {{}}\n"));
        }
        let mut table = vec![api.len() as u8 + 1 + u8::from(threaded)];
        table.extend(b"\x06memory\x02\0");
        for name in api {
            put(&mut table, name.as_bytes());
            table.extend([0, 0]);
            js.push_str(&format!("export function {name}() {{ wasm.{name}(); }}\n"));
        }
        if threaded {
            put(&mut table, b"__wbindgen_start");
            table.extend([0, 1]);
        }
        wasm.push(7);
        put(&mut wasm, &table);
        wasm.extend(b"\x0a\x07\x02\x02\0\x0b\x02\0\x0b");
        (wasm, js)
    }

    #[test]
    fn generated_imports_resolve_only_in_the_named_module() {
        let (wasm, js) = complete_player(true, false, false);
        validate(&wasm, js.as_bytes(), true, None).unwrap();
        let renamed = js.replace(r#""env":imp"#, r#""other":imp /* "env":imp */"#);
        let wrong = js.replace(r#""env":imp"#, r#""env":other,"other":imp"#);
        for stale in [renamed, wrong] {
            let error = validate(&wasm, stale.as_bytes(), true, None).unwrap_err();
            assert!(error.to_string().contains("Wasm import"));
        }
        let alternate = js.replace(r#""env":imp"#, r#""custom":imp,"env":imp"#);
        validate(&wasm, alternate.as_bytes(), true, None).unwrap();
    }

    #[test]
    fn custom_and_verification_players_only_need_the_selected_surface() {
        for (portable, planar) in [(false, false), (true, false), (true, true)] {
            let mode = Some((portable, planar));
            let (mut wasm, js) = complete_player(false, portable, planar);
            validate(&wasm, js.as_bytes(), false, mode).unwrap();
            // Verification builds retain additional names.
            wasm.extend(b"\0\x05\x04name");
            validate(&wasm, js.as_bytes(), false, mode).unwrap();
            assert!(validate(&wasm, js.as_bytes(), false, Some((!portable, false))).is_err());
            assert!(validate(&wasm, js.as_bytes(), true, mode).is_err());
        }
    }

    #[test]
    fn marker_text_or_a_global_is_not_a_function_export() {
        let (mut wasm, js) = complete_player(false, false, false);
        let field = b"webframeclock_input_tick";
        let at = wasm.windows(field.len()).position(|w| w == field).unwrap();
        wasm[at + field.len()] = 3;
        wasm.push(0);
        put(&mut wasm, field);
        assert!(
            validate(&wasm, js.as_bytes(), false, None)
                .unwrap_err()
                .to_string()
                .contains("webframeclock_input_tick")
        );
        for bad in [
            b"\0asm\x01\0\0\0\x07\xff\xff\xff\xff\xff".as_slice(),
            &wasm[..at],
            &wasm[0..7],
        ] {
            assert!(Client::read(bad, false).is_err());
        }
    }

    #[test]
    fn bindings_match_each_call_and_ignore_docs_and_literals() {
        let (wasm, js) = complete_player(false, true, false);
        let mode = Some((true, false));
        for replacement in [
            "// export class SoundPlayer {}",
            "/* export class SoundPlayer {} */",
            "'export class SoundPlayer {}'",
            "`export class SoundPlayer {}`",
        ] {
            let bad = js.replace("export class SoundPlayer {}", replacement);
            assert!(
                validate(&wasm, bad.as_bytes(), false, mode)
                    .unwrap_err()
                    .to_string()
                    .contains("SoundPlayer")
            );
        }
        for call in [
            "wrong()",
            "soundplayer_control(x)",
            "soundplayer_control(call(1,2),3)",
            "/*soundplayer_control()*/",
        ] {
            let bad = js.replace("wasm.soundplayer_control()", &format!("wasm.{call}"));
            assert!(validate(&wasm, bad.as_bytes(), false, mode).is_err());
        }
    }

    #[test]
    fn shared_memory_and_thread_workers_require_the_actual_threaded_adapter() {
        let (wasm, js) = complete_player(true, false, false);
        validate(&wasm, js.as_bytes(), true, None).unwrap();
        assert!(validate(&wasm, js.as_bytes(), false, None).is_err());
        let bad = js.replace(
            "wasm.__wbindgen_start(thread_stack_size);",
            "/* wasm.__wbindgen_start(thread_stack_size) */",
        );
        assert!(validate(&wasm, bad.as_bytes(), true, None).is_err());
    }
}
