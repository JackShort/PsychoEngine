# Portable field verification

The [captured results](public.json) combine a local native host, an exported WebGPU player and a development session on the same build. The host and player digests identify the exact development builds used before the 206 pin.

* The [Psychoscript fixture](../../../tests/fixtures/text-field.psy) replaced a backward selection with IME preedit, restored it and committed one change. The preview left the original value intact.
* The [CLI test](../../../tests/text_field.py) replayed 20 normalized events. It checked the seven committed changes, final selection and MCP snapshot restoration.
* The [standalone check](../../../tests/text-field.mjs) delivered ordinary keyboard, Unicode and Chromium IME input. The final UI digest matched the headless replay after leaving and reentering the field. In the rendered field, 847 pixels changed by more than 25 blue-channel levels between Home and selecting the first two graphemes. The check also found one accessible textbox. Browser frame numbers depend on scheduling.
* The development session inserted 1,023 ASCII characters followed by a single seven-unit UTF-16 grapheme. The Rust tree and platform mirror agreed before and after Backspace. Two malformed input batches were rejected before processing their first action.

Run from the engine directory with a matching CLI and player. The browser path requires the local Playwright harness and WebGPU.

```sh
python3 -B tests/text_field.py --engine target/debug/engine --client target/client --browser
```

Omit both player options to test native authoring, replay and MCP. CPU tests in [text_field.rs](../../../crates/interface/src/tests/text_field.rs) also exercise captured pointer selection, RTL, clipping and stale offsets. These checks cover editing and presentation. Installed font coverage and physical assistive devices require separate testing.
