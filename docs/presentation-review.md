# Offline presentation review

Collect existing game captures and measurements with Python 3.9 or newer. The collector uses the standard library. It does not launch games or require an engine process.

```sh
python3 -B tools/collect_presentation.py plan.json review-pack
python3 -B tools/collect_presentation.py --check review-pack
```

Choose a new output directory. The collector builds and checks a temporary directory before moving it into place. Open `review-pack/index.html` directly in a browser. The viewer works offline and makes no requests to external services. Keep the entire folder together when moving it. It contains original source media, which may be private or subject to restrictions on redistribution.

**Frames** shows game, build, group and profile selectors when alternatives exist. Use the arrow keys or the filmstrip to change shots. Click a frame to examine the original. Playback is local and starts only on request. The waveform shows absolute PCM peak amplitude across channels for each bin.

**Compare** pairs media with the same game, source, case name and format. Select either build or profile independently. Equal-size images support a draggable wipe. Different tick intervals, camera placement and content can invalidate a direct visual comparison. The viewer does not align or interpolate images.

**Coverage** lists builds separately, with file counts by reported profile, route totals, motion pairs, missing cases and failed checks. Use the JSON for exact identifiers and recorded hashes.

## Input plan

Paths resolve relative to the plan. Absolute local paths also work. Use trusted evidence directories and explicit file names. Identifiers begin with an ASCII letter or digit and may also contain dots, underscores and hyphens. Titles and prompts are plain text. This example requests an optional case on one particular build. Replace the IDs and paths with your own records.

```json
{
  "schema": 1,
  "title": "Presentation review",
  "games": [
    {"id":"example","title":"Example","start":"arrival","compare":"arrival",
     "focus":"Check character separation from the background and readability of prompts."}
  ],
  "collections": [{
    "label":"Candidate",
    "verification":"evidence/verification.json",
    "playtests":"evidence/playtests.json",
    "devices":{"example":"evidence/device"},
    "cues":{"example":{"export":"example/dist/BUILD","names":["confirm"]}}
  }],
  "requirements": [
    {"game":"example","build":"BUILD","profile":"standard","source":"device","cases":["arrival"]}
  ]
}
```

All input groups are optional. Supply at least one game or evidence source. The collector rejects unknown fields on plan entries, duplicate case keys and duplicate JSON keys. A case key consists of the game, build, profile, source and case identifier. Supported profiles are `standard`, `compact` and `unspecified`.

- `games` controls order, display names, initial shots and a human review prompt. A collection can also supply display names.
- `collections` links the collection verification report, schema 1 playtest report and per-game device directories. Use multiple entries to compare different builds. The collector cross-checks collection, file counts, game IDs, build and manifest hashes, launch identity, revision and device proofs. The route results come from the recorded assertions, with native status, receipts and recording digests checked for equality. The collector does not execute the routes. Each device directory supplies `proof.json`, `CASE.png` and `CASE.json`. Both files must match the hashes in the proof. A missing file is reported as a gap. A present file with conflicting identity or hash aborts assembly. Frame and tick ranges bracket the screenshot. Device frame p95 summarizes the associated snapshot and cannot qualify a release benchmark.
- `cues` optionally supplies isolated WAVs. The export manifest must match the collection. Cue names resolve to `app-BUILD/audio/NAME.wav` with a verified manifest hash. A source cue and a scheduled event count do not establish audible playback or mix quality.
- `requirements` specifies exact cases. Supported sources are `device`, `motion`, `cue`, `image`, `video` and `audio`. An item on another build or profile cannot fill a gap. The collector imposes no extra case list.
- `assets` adds named files with a supplied SHA-256, optional integer `tick` and optional `note`. The case source follows the file format. The declared game, build and profile come from the collector's plan. Use the same case name for a comparison pair.

```json
{
  "schema": 1,
  "assets": [
    {"game":"example","build":"BUILD","profile":"standard","case":"arrival",
     "path":"captures/arrival.mp4","sha256":"REPLACE_WITH_64_LOWERCASE_HEX_DIGITS",
     "tick":160,"note":"Gameplay recording with sound"}
  ]
}
```

PNG inputs must be noninterlaced 8-bit grayscale or RGB with optional alpha, up to 8192 pixels per side, 16,777,216 pixels and 64 MiB. Other media may be up to 256 MiB per file. Use signed 16-bit PCM WAV with up to eight channels, Ogg audio, MP4 or WebM video. Compressed audio and video receive header and digest checks. Decoding depends on the review browser and codecs.

## Optional roster sweep

A motion study uses the output of `tests/motion-sweep.mjs` and optional `tests/motion_roster.py` diagnostics. Add a `motions` array to the plan. Each study supplies one game and build. The default profiles are Standard and Compact. Request a subset explicitly for a single-profile study.

```json
{
  "schema": 1,
  "motions": [
    {"game":"example","build":"BUILD","root":"evidence/motion",
     "label":"Roster comparison","export":"example/dist/BUILD","profiles":["standard","compact"]}
  ]
}
```

The collector reads `standard/result.json` and `compact/result.json` with their associated PNGs. It requires profile agreement and matching source fingerprints. With `export`, all four fingerprints must also match the actual player Wasm, scene, scenery manifest and bytecode in the identified export. A supplied `public.json` must identify that build and the same diagnostic tick. The paired image is `pair.png`. Historical records without the export retain a weaker association, shown explicitly in the viewer. The sweep producer names its screenshots without image digests. These frames receive a hash at collection time. No frame is silently reassigned to a newer build.

The collector reports a gap if both build references are absent or if a sweep shares a collection build without its matching export. It independently checks selected recorded invariants for roster, contacts, attachments, replay, held frames and banners. It also checks unchanged state and the rider and mount relationship if a public diagnostic is present. These are a subset of the full sweep assertions. Inspect the original sweep records and invocation result for complete qualification. A held image cannot establish smooth motion, human recognition of a banner or artistic approval.

## Machine contract

The collector prints JSON to standard output after assembly or integrity checking. Exit statuses are stable.

| Exit | Meaning |
|---|---|
| 0 | All supplied records were collected, requested cases are present and selected machine checks have no reported failures. |
| 2 | Invalid input, identity conflict, changed file or integrity error. An assembly error leaves no new pack. |
| 3 | A usable pack has missing evidence. |
| 4 | A usable pack includes failed machine checks. This takes precedence over missing evidence. |

The machine-readable `review.json` contains `schema`, `games`, `collections`, `items`, `failed`, `missing`, `machine` and `human`. Each item has a relative content-addressed media path, SHA-256, length, format, provenance and available measurements. `--check` uses the matching version of the collector and HTML template to verify the viewer against this record and the media against their hashes. This detects stale or damaged copies. Authenticating the original evidence still depends on trusted source reports. The output contains no approval field or signing workflow. Human status always remains `pending`.

## Tests

```sh
python3 -B tests/presentation_review.py
python3 -B tests/presentation_review.py complete-collection-plan.json
node tests/presentation_view.mjs review-pack
```

The optional second run uses a local plan with complete underlying files and a device capture. It checks relocation, altered media, source receipts and build-specific requirements on temporary copies. The optional viewer test uses Playwright and Chromium in offline mode with GPU disabled. Supply `PSYCHOENGINE_PLAYWRIGHT` and `CHROMIUM` for explicit paths, or use the existing development test environment.
