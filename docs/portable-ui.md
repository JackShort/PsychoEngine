# Portable game interfaces

Start from the blank template. The authoring surface is a project revision and three editable files. Use `ui.read` to fetch their combined source. Use `ui.set` with `base`, `source` and `requestKey` to stage the replacement. The source has `jsx`, `css` and the fields from `ui/config.json` at the same level. `workspace.sync` on the main branch materializes the files. A running build stays pinned until an explicit update.

The compiler transforms JSX to Psychoscript, compiles the stylesheet and checks input bindings. It rasterizes supported SVGs, validates PNGs and bundles selected fonts into `interface.pui`. Rust computes layout with Taffy, resolves input and focus, shapes text with rustybuzz and submits a shared WebGPU atlas. The browser supplies device events, an accessibility mirror, text composition, startup messages, local storage and audio. The engine provides no visual editor. Native desktop adapters have not been qualified.

## A working button

```jsx
function Action(p) {
  return <button id={p.id} onPress={p.action} autofocus>{p.children}</button>
}
function handle(e, state, u) {
  if(e.action==="open")command("start")
  if(e.action==="mark")send({kind:"mark", at:u.game.tick})
}
function view(u) {
  if(u.game.phase==="menu")
    return <screen id="menu"><Action id="begin" action="open">Begin</Action></screen>
  return <screen id="hud"><Action id="mark" action="mark">Mark</Action></screen>
}
```

```css
screen { align-items:center; justify-content:center; font-size:18px; }
button { padding:12px 28px; border-radius:6px; background:#e5c689; color:#162525; }
button:focus { border:2px solid #fff; }
@media(max-height:450px) { button { padding:9px 18px; } }
```

In the gameplay module, read the mark from `frame.uiEvents`. `send` queues a data record for the next tick. `emit("jump")` queues a one-tick action. `command("axis",{name:"moveX",value:1})` holds a level until released by value 0. End it on cancellation as well. `command` also handles platform actions such as start, pause, resume, sound, settings, select, camera, save and replay. See [the shared player components](../examples/programs/lib/play.jsx) for pause, controls, import and export. The library is expanded into project source by [the example authoring tool](../scripts/author.py).

The runtime calls `handle(event,state,ui)` for routed events and `view(ui)` to obtain a new tree. Component functions receive props and the same view context. Use stable IDs and event names, for example `onPress="open"`. Keep interface data in `ui.state` or `local(id,initial)`. Gameplay state, timers, progression and item ownership belong in [the deterministic SDK](sdk.md). `ui.game.state`, `ui.game.hud`, `ui.game.tick` and `ui.game.outcome` expose committed values. `ui.game.phase`, `settings`, `input`, `selected` and `hasSave` belong to the player.

## Formatting and resources

- `ui.schema` returns the exact CSS properties, available lengths, selectors, helpers and event names. Use element, class, ID, descendant and state selectors, CSS custom properties, flex, grid, block and absolute layouts. Width and height conditions use `@media(min-width:700px) and (max-height:640px)`. Unsupported properties and unsupported layout values are errors. This is a subset of CSS.
- Use `transition` for changed properties and `@keyframes` with `animation` for timed motion. Supply deterministic `timeMs` and `atMs` in inspections. Test `reducedMotion` independently. The viewport supports `size` in CSS pixels, `scale`, `pixelRatio`, `textScale`, `safeArea` in top/right/bottom/left order, `theme`, `locale`, `variables` and `contrast`.
- Map `fonts` from family alias to a project TTF/OTF asset ID or `builtin:mono`. Map `images` to PNG/SVG assets. Use `<image src="frame" slice={8}/>` for nine-slice panels. SVG inputs cannot fetch external references. The current atlas is 2048 square, with a 12 MiB input budget and 16,384 total quads. Inspect `draw.dropCount`.
- Localize with `strings` keyed by locale, `t(key,fallback)` and `stringKey` for inspection. Use `themes` for maps of CSS custom properties. Check right-to-left text with a font that covers the chosen script.
- Use `world={[x,y,z]}` to anchor a node in the shared world. The default depth test respects scene occlusion. `depth="always"` keeps a marker readable through surfaces. Pointer handlers receive `event.detail.world` and `event.detail.ray` when available.
- For drag and drop use `draggable`, `dropTarget` and `onDrop`. The source is `event.detail.from`.

## Agent authoring and inspection

Call `ui.transform({jsx})` with draft JSX or omit the argument to lower the saved revision. The returned `transformed` string contains the calls and source positions used by the compiler. Both `ui.transform` and `ui.schema` publish the ambient [type declarations](../crates/interface/src/ui.d.ts). Editors can use these declarations. Builds check the executable module, style grammar and packaged resources.

Use `virtualize(id,items,rowHeight,visibleCount,renderRow,overscan,keyOf)` inside a scroll container with fixed-height rows. The final two arguments are optional. Keep selection in interface state by stable key. The engine mounts the visible window and overscan, representing the remaining rows with spacers. Keys for up to 4,096 items come from `keyOf(item,index)`, an object's `key` or `id`, a primitive string or integer, or the object's index. Require unique keys after conversion to strings. Larger collections use positional indices and reject an explicit key function.

```js
const item={list:"volumes",key:93}
const before=await call("runtime.ui",{attachment,item})
if(before.ui.item.found && before.ui.item.available){
  const actions=[{type:"reveal",node:item.list,key:item.key}]
  await call("runtime.input",{attachment,actions,requestKey:ctx.task+"/scroll"})
}
const visible=await call("runtime.ui",{attachment,item,details:true})
```

Both `ui.test` and `runtime.ui` accept `item` and report logical offsets plus a CSS-pixel wheel target even before the item mounts. Inspect `ui.windows` for mounted keys, indices and IDs. Live reveal moves the pointer and dispatches a wheel event. Its receipt reports the observed item before and after scrolling. A blocker can prevent the reveal. In `ui.test` the same action is a direct scroll. Tab and controller traversal can scroll adjacent rows across the mounting boundary. Direct focus, activation, controller simulation, viewport previews and test screens are labeled experiments. Live `click` by node uses the inspected hit point and ordinary browser input.

## Perspective controls

An interactive flat surface in a spatial scene has an explicit logical width and height. Supply its top-left point and two complete spans in world metres. Bind the vectors to the same committed game state as other labels and controls.

```jsx
function Ticket(p) {
  const pose={origin:[-1.44,2.1,1.6],right:[2.9,0,-.9],down:[0,-1.65,0]}
  return <panel id="ticket" surface={pose} depth="scene"
           style={{width:400,height:230}}>
    <button id="claim" onPress="stamp">Stamp ticket</button>
  </panel>
}
```

Rust projects the layout and inverts the same transform for picking. The GPU interpolates the glyphs, fills and images in perspective. Each row reports projected corners in logical screen pixels and a candidate `hitPoint`. A spatial pointer event supplies `detail.surface` with the surface ID, `local` coordinates, normalized `uv` and a world `point`. Keyboard activation has no pointer coordinates. Use `detail.ray` for additional collision checks.

After temporal resolve, the UI uses the camera's stable projection. Only scene depth lookups apply the current camera sample offset. In a live capture inspect `renderer.interface.projection` and `renderer.interface.sceneDepthOffset`. The latter is a pair of normalized texture offsets. A stationary panel should keep the same inspected corners as the renderer cycles through samples.

Up to 32 surfaces share the instance budget. A back face is hidden unless `twoSided:true`. A surface crossing the near plane is hidden as a whole. The default scene depth test uses the GPU depth buffer per fragment. Pointer picking rejects nearer terrain and, in spatial scripted games, nearer solid bodies in the committed physics snapshot. `surface.mask` selects layers and `surface.ignore` skips one body. `ui.trace` reports an obstructed press with the blocking hit. Headless checks need a bound `run` for body tests. A render-only mesh can obscure pixels without blocking input, so give important occluders matching colliders. `depth="always"` bypasses scene depth. Use sprites and ordinary controls for planar games.

## Input and accessibility

Name each actionable node. Text descendants can supply the name of a button. The engine folds them into a single accessible control and excludes decorative nodes under `aria-hidden`. Set `aria-label` or `label` for a nontext image or input. Use `role="status"` for polite announcements or `aria-live="assertive"` for urgent updates. Keep data in the same UI tree that supplies the visible interface.

```jsx
function Volume(p){
  return <slider id="music" aria-label="Music level" min={0} max={100}
        step={5} value={p.level} onChange="music"
        style={{width:220,height:38,background:"#244b54"}}>
    <text>{p.level+"%"}</text>
  </slider>
}
function handle(e,s){
  if(e.action==="music")s.music=e.detail.value
  if(e.action==="captions")s.captions=e.detail.checked
  if(e.action==="edit")s.name=e.detail.text
}
function view(u){
  return <screen id="options" style={{flexDirection:"column"}}>
    <Volume level={u.state.music}/>
    <switch id="captions" checked={u.state.captions} onChange="captions">
      {u.state.captions?"Captions on":"Captions off"}
    </switch>
    <input id="visitor" aria-label="Visitor name" value={u.state.name} onInput="edit"/>
  </screen>
}
```

Set `initial` to `{"music":50,"captions":true,"name":""}` in the source. The author draws controls and owns their values. Sliders quantize pointer positions, captured drags, arrows, Home, End, Page Up, Page Down and directional controller input. Use `orientation="vertical"` for a vertical slider. A slider's `onChange` gets `detail.value`, `detail.previous` and `detail.fraction`. Checkbox and switch activation flip `detail.checked`. Radio activation requests `true`, leaving group selection to the interface. Style the active choice from `checked` or supply `selected` for the `:selected` selector.

### Single-line text fields

`input` accepts a controlled string or starts empty. For a controlled field, update the value in `onInput` from `e.detail.text`. Enter sends the current value to `onSubmit`. Each field keeps its own directed selection by stable ID. For an empty value, `placeholder` is only a label in the rendered field. It adds no characters to the value.

Left and Right move one extended Unicode grapheme at a time. Home and End move to the start and end, as do Up and Down. Hold Shift to extend a selection. Control+A or Command+A selects all. Backspace removes the preceding grapheme and Delete removes the following one. Both remove a selected range when present. Pointer presses place the caret and drags extend the selection. Keyboard navigation follows the field's base direction. Mixed-direction text uses the shaper's visual runs for highlighting and a single insertion edge per logical boundary. Fonts still need coverage for visible glyphs.

Type into a selection to replace it. During IME composition, the engine underlines the preview in place and leaves the committed text and selection intact. `onComposition` receives the preview in `detail.text`. Commit emits one `onInput`. An empty composition end cancels. A focus change drops the preview. The browser mirrors selection in its one accessibility field and leaves the active IME in control during composition.

Reproduce an edit in `ui.test` with a focused field containing at least three graphemes.

```js
const result = await call("ui.test", {inputs: [
  {type:"focus", node:"visitor"},
  {type:"selection", anchor:3, caret:1},
  {type:"composition", text:"ni"},
  {type:"compositionend", text:"你"},
  {type:"key", key:"End", shift:true}
]})
return result.ui.rows.find(row => row.id === "visitor").selection
```

Both `anchor` and `caret` are zero-based offsets in the committed value, measured in extended grapheme clusters. The active end is `caret`. A backward selection has `anchor > caret`. Send `node` with text, selection or keyboard events to discard delayed input for a field that has lost focus. Invalid selection offsets are rejected. When a controlled value shrinks, saved offsets clamp to its new length. Snapshots include the directed selection and current preedit.

`onSelect` receives `detail.anchor` and `detail.caret` on explicit selections and movement. Text changes carry the resulting pair in `onInput`'s `detail.selection`. Inspect `row.value` for committed text and `row.text` for displayed text. `row.selection` includes `length`, `composing`, a parallel `utf16` pair for platform integrations, and logical-screen `caretBounds` and `highlights`. During composition the rectangles describe the preview caret and underline. The player draws the same rectangles and clips glyphs to the field. Values and input events are limited to 4 KiB each in UTF-8. Pasted line breaks are stripped. This model has no rich text, undo history or word-wise navigation.

A contact owns its capture by pointer `id` until release or cancellation. Up to 16 contacts can interact concurrently. A new modal scope cancels captures outside the scope. Use `onCancel` and `onPointerUp` to release any held action. A controller Back uses an authored Back binding or falls back to the Escape shortcut. Text entry suppresses game hotkeys while editing.

With `runtime.ui({attachment,details:true})`, compare `ui.readingOrder`, the active scope and the actual platform `ui.mirror`. The canvas is the only page tab stop. While editing, the browser hands text composition to one labeled, programmatically focused field and hides the other copy from accessibility tools. Outside composition, compare `ui.mirror.entry.utf16` with the focused row's `selection.utf16`. A physical screen reader or gamepad requires separate hardware testing.

### Mouse cursor and relative look

Set `controls.cursor` in the project’s gameplay controls or in `presentation.controls`. A supplied presentation map replaces the gameplay map. Inspect the compiled choice with `ui.bindings` and discover the contract with `ui.schema`.

| Mode | During gameplay |
| --- | --- |
| `visible` (default) | Use a free cursor for selecting units, menus or pointing. |
| `hidden` | Hide the cursor over the game surface. Screen coordinates still work. |
| `captured` | Request [Pointer Lock](https://developer.mozilla.org/en-US/docs/Web/API/Pointer_Lock_API) on a real mouse or keyboard gesture. Hide the cursor and read relative movement across screen edges. Set `look:true` to route it into `lookX` and `lookY`. |

```js
const controls = {cursor:"captured", look:true, move:true,
                  actions:[{id:"inspect",key:"KeyE",mouse:0}]}
// From a portable JSX event handler
command("cursor", {mode:"hidden"})                  // change for this play session
command("cursor", {mode:"captured", persist:true})  // remember for this game in this browser
command("cursor", {mode:"default", persist:true})   // forget the preference
```

The single-player controls sheet cycles through the available modes. Pause, a modal interface, text editing, lost focus and the result screen restore the cursor. Escape or loss of an acquired lock pauses play. Resume from a player gesture to capture it again. A denied or unavailable request falls back to `hidden` for that play interval. Only the browser can grant pointer lock. Touch alone never requests a lock. Instead, a touch drag on the game surface supplies the look levels, measured per finger. A finger that comes down on an interactive node, such as a game's own `Hold` button, operates that node and never turns the view. The multiplayer player keeps this choice local to the seat, releases for its session dialog and never pauses the host. A seat without the look axes of a shared look map defaults to a visible pointer. Seat overrides end on disconnect.

Read `ui.game.cursor` in a view or `input.cursor` in an attached runtime. `mode` is the requested policy. `actual`, `locked`, `supported`, `pending`, `attempts` and `error` describe the platform. A captured mouse supplies relative look displacements on committed steps. Recordings preserve the gameplay inputs and leave platform cursor ownership local. The browser check in [tests/cursor.mjs](../tests/cursor.mjs) uses a real exported Periastron build (`REPORT=target/<report> node tests/cursor.mjs`).

## Verification and updates

Use `ui.test` to supply `viewport`, `model` and a time-ordered `inputs` array. A supplied `run` binds the committed world at its pinned revision, including SDK state and the camera. Inspect `sample.tick`, `sample.digest` and `sample.alpha`. A provided `source` tests an edit in isolation. A `snapshot` restores interaction state. This call neither advances the run nor commits emitted commands. The returned draw list and semantic tree are headless results. Depth and final pixel colors require the live renderer.

For the presented frame, attach to a development instance and call `runtime.ui` or `runtime.capture`. Each portable tree includes a `stamp` with the renderer frame, tick, sequence and run identity. Use a single capture for a synchronized image and tree. The separately sampled DOM mirror in `runtime.ui` can lag a presentation by one frame. Each route in `ui.trace` records the target and bubble path. Handled routes identify each recipient, action and JSX location. Inspect `input.devices` for recent physical controls, `input.trace` for normalized levels and pulses, and gameplay state for the result. Device metadata is local diagnostics. Exported recording files carry the simulation ledger.

Input and `ui.reload` need a control attachment. Build the replacement revision first. A candidate must accept the existing state version, activate its current screen without issuing commands and fit the atlas and draw budgets. Invalid candidates leave the prior view unchanged. A running development player retains one previous interface. If a handler, layout or resource fails after mounting, the player drops the failed batch, restores the interface at the swap boundary, clears active captures and draws the current committed world. Inspect `ui.rejectedEdit` for the reason, affected package IDs and triggering JSX action when available. Earlier committed gameplay effects stay committed. Switching between planar and spatial rendering needs a new player.

## Verified browser record

The [saved observations](evidence/portable-ui/report.json) identify the host and Wasm by SHA-256. These tests used pair 161, Chromium 147.0.7727.15 and two builds authored on separate revisions of one blank project. The host and Wasm stayed unchanged throughout the test.

| Build | Observed behavior |
|---|---|
| Folio `c8873b5fa95d3c44e51b` | The [opening menu](evidence/portable-ui/opening.png) led into a 120-item collection. A pointer drag packed volume 2. A wheel scroll revealed [volume 93](evidence/portable-ui/reveal.png), followed by controller traversal to 94. A failed replacement and a late handler exception preserved selection and scroll. The [HUD](evidence/portable-ui/interactive.png) reported the west reply and one committed stamp. |
| Folio, narrow viewport | The [German label](evidence/portable-ui/localized.png) fit at 460 × 800 and 1.08 text scale. The [right-to-left preview](evidence/portable-ui/rtl.png) reversed the control positions and respected safe areas. |
| Perspective ticket `e6d5761a8f1f1b73219f` | A [projected button](evidence/portable-ui/ticket.png) received a physical click and [updated the HUD](evidence/portable-ui/stamped.png). Of 11,687 green fill pixels in the [always-visible pass](evidence/portable-ui/overlay.png), 7,316 disappeared [behind the box](evidence/portable-ui/occluded.png) at the same pose. The export verified 19 raw files, 19 gzip payloads and three Brotli payloads. |

Before the projection fix, two frames of a stationary ticket in build `000d2f8affda9d143321` differed by up to 0.711 logical pixels on one axis. The corrected live test observed all eight distinct camera jitter offsets with maximum corner movement of 0.000062 pixels. The shader test checks both pipeline variants and the packed buffer layouts.

## Repeat the checks

```sh
cargo test --offline -p interface --features compiler --lib
cargo test --offline -p player --test portable_ui
node tests/ui-devices.mjs
python3 -B tests/text_field.py --client target/client --browser
python3 tests/portable_ui.py --out target/folio-check
python3 tests/ui_surfaces.py --folio target/folio-check
node tests/ui-record.mjs
```

Use a fresh output folder and the local Chromium environment. The first public workflow creates [Folio](../tests/fixtures/folio.ui/game.jsx) from the blank template. It exercises the animated menu, keyboard focus, virtual inventory, drag and drop, dialogue, HUD, deterministic replay, live edits and rollback. The second runs [a Psychoscript program](../tests/fixtures/panel-check.psy) on a private branch. It lowers JSX, tests and restores a headless projected click, seals the edit and exercises a standalone WebGPU export with touch, text composition and assistive activation. The final command independently checks the saved [evidence record](evidence/portable-ui/report.json) and image hashes. See [the planar renderer](planar.md) for UI-only projects and batched 2D worlds.

The [text field test](../tests/text_field.py) authors a fresh field through [Psychoscript](../tests/fixtures/text-field.psy), replays 20 device events through the CLI and restores the snapshot over MCP. Its browser pass compares rendered selection pixels, Unicode keyboard edits, IME replacement, tab focus and the final UI digest against those events. The [recorded run](evidence/text-field/README.md) also checks live text insertion across the former 1,024-unit cutoff and rejects malformed batches. Omit both options to run the headless check alone.

The panel browser test includes a virtual controller injected through the Gamepad API. It exercises connection while Accept is held, directional focus, a slider, a switch, disconnection, reconnection, neutral input and a fresh Accept edge. Its Chromium IME test commits `你` and checks that the value returns from the portable state after a focus change. The bundled test fonts do not cover all scripts. The narrow right-to-left capture verifies layout using fallback English strings. A separate mixed Hebrew, Latin and Arabic sample checks missing-glyph reporting.
