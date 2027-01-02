# Portable game interfaces

Start from the blank template. The authoring surface is a project revision and three editable files. Use `ui.read` to fetch their combined source. Use `ui.set` with `base`, `source` and `requestKey` to stage the replacement. The source has `jsx`, `css` and the fields from `ui/config.json` at the same level. `workspace.sync` on the main branch materializes the files. A running build stays pinned until an explicit update.

The compiler lowers JSX to plain calls, compiles the stylesheet and checks input bindings. It rasterizes supported SVGs, validates PNGs and bundles selected fonts into `interface.pui`. The engine computes the layout, resolves input and focus, shapes text and submits one shared WebGPU draw list. The browser supplies device events, an accessibility mirror, text composition, startup messages, local storage and audio. The engine provides no visual editor. Native desktop adapters have not been qualified.

If the opening view requires higher-resolution textures, the [startup loading phase](material-detail.md#wait-for-selected-materials-in-the-opening-screen) can hold the menu while the stock player uploads selected materials. Use the `loading` model to show progress in the same portable interface.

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

In the gameplay module, read the mark from `f.ui_events<T>()`, where `T` is a struct with the fields of the record. `send` queues a data record for the next tick. In the exported player, call `command("start")` or `command("restart")` before `send({kind:"options", mode:state.mode})` in the same handler to pass settings to tick one. A paused menu can send settings for the first tick after resume. Starting a new run, restoring a save or returning to the menu discards events from the previous run. `emit("jump")` queues a one-tick action. `command("axis",{name:"moveX",value:1})` holds a level until released by value 0. End it on cancellation as well. `command` also handles platform actions such as start, pause, resume, sound, settings, select, camera, save and replay. See [the shared player components](../examples/programs/lib/play.jsx) for pause, controls, import and export. The library is expanded into project source by [the example authoring tool](../scripts/author.py).

Use `command("start",{seed:"session"})` to ask the stock desktop or web player for a positive 32-bit seed picked once per window or page load. The same request on `restart` reuses that seed. Combine it with a recorded run number in `send` to vary consecutive attempts. An explicit numeric `seed`, including zero, selects that exact value. Omitting it uses the project default. The game receives the resolved number as `f.seed`, and the recording stores the number so replay and restore require no new draw.

The runtime calls `handle(event,state,ui)` for routed events and `view(ui)` to obtain a new tree. Component functions receive props and the same view context. Use stable IDs and event names, for example `onPress="open"`. Keep interface data in `ui.state` or `local(id,initial)`. Gameplay state, timers, progression and item ownership belong in [the deterministic SDK](sdk.md). `ui.game.state`, `ui.game.hud`, `ui.game.tick` and `ui.game.outcome` expose committed values. `ui.game.phase`, `settings`, `input`, `selected` and `hasSave` belong to the player.

## Formatting and resources

- `ui/game.jsx` runs in an interpreter for a part of JavaScript. It knows functions and arrow functions, `const`, `let` and `var`, `if`, `for`, `while`, `break`, `? :`, `&&`, `||`, `??`, `?.`, arithmetic with `**` and the bit operators, objects, lists, template texts in backticks, destructuring, default values and `...`.
  - Lists have `length`, `at`, `concat`, `entries`, `every`, `fill`, `filter`, `find`, `findIndex`, `flat`, `flatMap`, `forEach`, `includes`, `indexOf`, `join`, `keys`, `lastIndexOf`, `map`, `pop`, `push`, `reduce`, `reverse`, `shift`, `slice`, `some`, `sort`, `splice`, `unshift` and `values`.
  - Texts have `length`, `at`, `charAt`, `concat`, `endsWith`, `includes`, `indexOf`, `lastIndexOf`, `padEnd`, `padStart`, `repeat`, `replace`, `replaceAll`, `slice`, `split`, `startsWith`, `substring`, `toLowerCase`, `toUpperCase`, `trim`, `trimEnd` and `trimStart`. A search takes a text and not a regular expression.
  - There are also `Math` without `random`, `toFixed`, `String`, `Number`, `Boolean`, `parseInt`, `parseFloat`, `isNaN`, `JSON`, `structuredClone`, `Array.from`, `Array.isArray`, `Object.keys`, `values`, `entries`, `fromEntries` and `assign`.
- Everything else is an error that names the line, such as ``ui/game.jsx:12: `switch` is not known here. Write if and else``. That goes for `switch`, `try`, `class`, `import`, `async`, `this`, `Map`, `Set`, `Date`, regular expressions, timers, unknown methods and names that nobody declared. `ui.test`, `qa.check` and the build tell all of them at once.
- Some things differ from JavaScript. A list or an object is copied when it goes into another name or into a function, so a change there leaves the original as it is. A value that is missing counts as 0 in arithmetic, and a part of it is missing too. A division by 0 gives 0. `Math.sin` and its relatives can differ in the last digit, also between browsers. A view or an event that takes more than a million steps counts as an endless loop and is an error that names the line. `"stepLimit"` in `ui/config.json` sets another number, from 1000 to 1000000000. Compiled Venom menus have no such limit.
- `ui.schema` returns the exact CSS properties, available lengths, selectors, helpers and event names. Use element, class, ID, descendant and state selectors, CSS custom properties, flex, grid, block and absolute layouts. Width and height conditions use `@media(min-width:700px) and (max-height:640px)`. The same block accepts `(prefers-contrast: more)` and `(prefers-reduced-motion: reduce)`, each also with `no-preference`. Unsupported properties and unsupported layout values are errors. This is a subset of CSS.
- Use `transition` for changed properties and `@keyframes` with `animation` for timed motion. Supply deterministic `timeMs` and `atMs` in inspections. Test `reducedMotion` independently. The viewport supports `size` in CSS pixels, `scale`, `pixelRatio`, `textScale`, `safeArea` in top/right/bottom/left order, `theme`, `locale`, `variables` and `contrast`.
- `background` takes a color or a gradient of two colors, such as `linear-gradient(to top, #000c 20%, #0000 70%)`. Give a side or an angle in degrees first, or leave it out to go down. Each color can have a position from 0% to 100%. Without one they sit at the two ends.
- `text-shadow` takes `x y color` or `x y blur color`, such as `0 1px 4px #000c`. The blur is a length as in CSS, and a shadow lies under all letters of its text. A blurred shadow keeps its own copy of every glyph. Wide blurs use smaller copies.
- Map `fonts` from family alias to a project TTF/OTF asset ID or `builtin:mono`. Map `images` to PNG/SVG assets. Use `<image src="frame" slice={8}/>` for nine-slice panels. SVG inputs cannot fetch external references. Each image can be up to 2048 × 2048 pixels. The portable package allows 32 MiB including image pixels, code and fonts. The interface supports 16,384 total quads. Inspect `draw.dropCount`, and see [text lost to full pages](#text-lost-to-full-pages).
- Localize with `strings` keyed by locale, `t(key,fallback)` and `stringKey` for inspection. Use `themes` for maps of CSS custom properties. Check right-to-left text with a font that covers the chosen script.
- Use `world={[x,y,z]}` to anchor a node in the shared world. The default depth test respects scene occlusion. `depth="always"` keeps a marker readable through surfaces. World-anchored nodes and `surface={...}` panels project cleanly into every stereo eye and split-screen view using each view's own camera projection and depth texture. Pointer handlers receive `event.detail.world` and `event.detail.ray` (plus `event.detail.hand` when triggered by a 3D WebXR ray).
- For drag and drop use `draggable`, `dropTarget` and `onDrop`. The source is `event.detail.from`. See [drag and drop](#drag-and-drop) for payloads, typed targets and the keyboard and controller equivalent.
- Tabs, selects, multi-line fields, dialogs and rich text are described under [controls for menus, inventories and chat](#controls-for-menus-inventories-and-chat).
- `view` runs again when something it read has changed, such as `ui.game.tick`, `ui.game.state` or `ui.scroll`. After an event it also runs when `handle` changed something. When `handle` left everything as it was, for example because it does nothing for a scroll, only the elements move. An element that `view` returns the same as before is kept with all that it holds. The style of an element is worked out again only when its own classes, states such as `:hover` or inline `style` changed, when something above it did that its rules or inherited values can depend on, or while its own transition or animation runs. A new window size, scale, theme, language or preference does it for every element. So give a value that changes in every frame to the element that shows it, as text or inline `style`. A class on the screen that changes in every frame costs the most.

## Captions

`ui.game.caption` is the line to read now, or an empty text. It is a [subtitle of a cutscene](cutscenes.md#subtitles) or else the [caption of a sound](presentation.md#sound), in the language of `ui.viewport.locale`. That is `en` unless your configuration sets another `locale`. The players only provide the line, so draw it where it fits, and leave it out if the player has turned captions off:

```jsx
{ui.state.captions && ui.game.caption && <text id="caption">{ui.game.caption}</text>}
```

## Agent authoring and inspection

Call `ui.transform({jsx})` with draft JSX or omit the argument to lower the saved revision. The returned `transformed` string contains the calls and source positions used by the compiler. Both `ui.transform` and `ui.schema` publish the ambient [type declarations](../plugins/ui/src/ui_types.blood). Editors can use these declarations. Builds check the executable module, style grammar and packaged resources. `ui/game.jsx` has no size limit of its own. Its compiled code counts towards the size of the interface package. Elements can nest 128 levels deep.

Use `virtualize(id,items,rowHeight,visibleCount,renderRow,overscan,keyOf)` inside a scroll container with fixed-height rows. The final two arguments are optional. Keep selection in interface state by stable key. The engine mounts the visible window and overscan, representing the remaining rows with spacers. Keys for up to 4,096 items come from `keyOf(item,index)`, an object's `key` or `id`, a primitive string or integer, or the object's index. Require unique keys after conversion to strings. Larger collections use positional indices and reject an explicit key function.

```sh
./pe --session "$SID" runtime.ui '{"attachment":"'"$ATTACHMENT"'","item":{"list":"volumes","key":93}}'
./pe --session "$SID" runtime.input '{"attachment":"'"$ATTACHMENT"'","actions":[{"type":"reveal","node":"volumes","key":93}],"requestKey":"scroll-93"}'
./pe --session "$SID" runtime.ui '{"attachment":"'"$ATTACHMENT"'","item":{"list":"volumes","key":93},"details":true}'
```

`ATTACHMENT` is the attachment of a [running game](live.md). Reveal the row only if the first answer has `ui.item.found` and `ui.item.available`.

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

The engine projects the layout and inverts the same transform for picking. The GPU interpolates the glyphs, fills and images in perspective. Each row reports projected corners in logical screen pixels and a candidate `hitPoint`. A spatial pointer event supplies `detail.surface` with the surface ID, `local` coordinates, normalized `uv` and a world `point`. Keyboard activation has no pointer coordinates. Use `detail.ray` for additional collision checks.

After temporal resolve, the UI uses the camera's stable projection. Only scene depth lookups apply the current camera sample offset. In a live capture inspect `renderer.interface.projection` and `renderer.interface.sceneDepthOffset`. The latter is a pair of normalized texture offsets. A stationary panel should keep the same inspected corners as the renderer cycles through samples.

Up to 32 surfaces share the instance budget. A back face is hidden unless `twoSided:true`. A surface crossing the near plane is hidden as a whole. The default scene depth test uses the GPU depth buffer per fragment. Pointer picking rejects nearer terrain and, in spatial scripted games, nearer solid bodies in the committed physics snapshot. `surface.mask` selects layers and `surface.ignore` skips one body. `ui.trace` reports an obstructed press with the blocking hit. Headless checks need a bound `run` for body tests. A render-only mesh can obscure pixels without blocking input, so give important occluders matching colliders. `depth="always"` bypasses scene depth. Use sprites and ordinary controls for planar games.

### Diegetic 3D headset panels and 3D laser-pointer picking

During a WebXR session, pausing, opening a dialog, or visiting the menu or result screen keeps the session alive and projects the portable JSX tree onto a **diegetic 3D curved or planar headset panel** (by default anchored 1.5 m in front of the viewer with level horizon, 1.5 m wide, 2.0 m cylinder curvature radius across 8 chord strips, and `depth="always"`). Configure it with `command("xr", {diegetic: {mode, distance, width, curvatureRadius, segments, depth, twoSided, follow}})`, inspect headset status via `ui.game.display.xr`, and annotate VR entry triggers with `xr="enter"` or `onPress="xr"` so the browser opens the session synchronously inside the triggering user gesture.

3D pointer and wheel events carrying `xrRay` (from a WebXR controller aim ray, articulated hand pinch ray, or gaze fallback) run deterministic 3D ray intersection in `packages/interface/src/pick.blood` against curved/planar diegetic panels, world-space `surface={...}` panels, and `world={[x,y,z]}` billboards—respecting backface culling and committed terrain/physics occlusion—and draw a per-eye reticle at the hit point. Hover, focus, press, slider drag, drag-and-drop (`detail.input === "xr"`), and thumbstick wheel scrolling all work inside VR without a keyboard or mouse. See [multi-view and WebXR](multi-view.md#stereo-webxr) for controller poses, hand tracking, haptics, and comfort options.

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

Left and Right move one extended Unicode grapheme at a time. With Control they move by word, and Control+Backspace and Control+Delete remove a word. Home and End move to the start and end, as do Up and Down. Hold Shift to extend a selection. Control+A or Command+A selects all. Backspace removes the preceding grapheme and Delete removes the following one. Both remove a selected range when present. Pointer presses place the caret and drags extend the selection. A second press in place selects the word and a third selects everything. The browser sends Option as the word key on a Mac and maps Command with an arrow to Home and End. Keyboard navigation follows the field's base direction. Mixed-direction text uses the shaper's visual runs for highlighting and a single insertion edge per logical boundary. Fonts still need coverage for visible glyphs.

Type into a selection to replace it. During IME composition, the engine underlines the preview in place and leaves the committed text and selection intact. `onComposition` receives the preview in `detail.text`. Commit emits one `onInput`. An empty composition end cancels. A focus change drops the preview. The browser mirrors selection in its one accessibility field and leaves the active IME in control during composition.

Reproduce an edit in `ui.test` with a focused field containing at least three graphemes.

```sh
./pe --session "$SID" ui.test '{"inputs":[
  {"type":"focus","node":"visitor"},
  {"type":"selection","anchor":3,"caret":1},
  {"type":"composition","text":"ni"},
  {"type":"compositionend","text":"你"},
  {"type":"key","key":"End","shift":true}
]}'
```

The answer has the resulting `selection` in the row `visitor` of `ui.rows`. Both `anchor` and `caret` are zero-based offsets in the committed value, measured in extended grapheme clusters. The active end is `caret`. A backward selection has `anchor > caret`. Send `node` with text, selection or keyboard events to discard delayed input for a field that has lost focus. Invalid selection offsets are rejected. When a controlled value shrinks, saved offsets clamp to its new length. Snapshots include the directed selection and current preedit.

`onSelect` receives `detail.anchor` and `detail.caret` on explicit selections and movement. Text changes carry the resulting pair in `onInput`'s `detail.selection`. Inspect `row.value` for committed text and `row.text` for displayed text. `row.selection` includes `length`, `composing`, a parallel `utf16` pair for platform integrations, and logical-screen `caretBounds` and `highlights`. During composition the rectangles describe the preview caret and underline. The player draws the same rectangles and clips glyphs to the field. Values and input events are limited to 4 KiB each in UTF-8. A `paste` event inserts its text at the selection, and pasted line breaks are stripped from a single-line field. Control+C and Control+X on a selection raise a `clipboard` platform command carrying the text. In the browser the native copy, cut and paste of the platform text entry do the same work. This model has no undo history, and an editable field holds plain text only.

`onPointerDown`, `onDrag` and `onPointerUp` also get `detail.fraction` as `[x, y]` in the box of the node handling the event. The top left is `[0, 0]` and the bottom right is `[1, 1]`. Captured drags clamp to those edges, and a bubbling event uses each ancestor’s own box. When a point cannot be projected onto the box, `fraction` is absent. `detail.point` remains unchanged.

A contact owns its capture by pointer `id` until release or cancellation. Up to 16 contacts can interact concurrently. A new modal scope cancels captures outside the scope. Use `onCancel` and `onPointerUp` to release any held action. A controller Back uses an authored Back binding or falls back to the Escape shortcut. Text entry suppresses game hotkeys while editing.

With `runtime.ui({attachment,details:true})`, compare `ui.readingOrder`, the active scope and the actual platform `ui.mirror`. The canvas is the only page tab stop. While editing, the browser hands text composition to one labeled, programmatically focused field and hides the other copy from accessibility tools. Outside composition, compare `ui.mirror.entry.utf16` with the focused row's `selection.utf16`. A physical screen reader or gamepad requires separate hardware testing.

On macOS, the desktop player hands the same list to screen readers, magnifiers and voice control. [How that works](native-player.md#screen-readers) also says what is different there. Windows and Linux have nothing like it yet. `u.viewport.screenReader` does not say whether such a program listens: it is always `true` in the desktop player. The browser never tells a page, so the field is missing there.

Besides the events of devices, a `value` event sets a slider or a whole field at once: `{type:"value", node:"music", value:70}` or `{type:"value", node:"visitor", value:"Ada"}`. The slider rounds to its step and calls `onChange`. The field takes the focus and calls `onInput`.

### Quitting and the close button

`u.game.quit.supported` says whether the game can close itself. It is true in the desktop player and false on a page, where a menu leaves the entry out. `command("quit")` then ends the game. A page that is asked anyway only notes an error.

The window's close button, Alt+F4 and, on a Mac, Command+Q and Quit in the Dock set `u.game.quit.requested`. A game that does nothing about it closes at once. To ask first, say `hold` while the question is on screen:

```jsx
function handle(e){
  if(e.action==="stay")command("quit",{cancel:true})
  if(e.action==="save")command("save")
  if(e.action==="save"||e.action==="leave")command("quit")
}
function view(u){
  if(u.game.quit?.requested && u.game.phase!=="menu"){
    command("quit",{hold:true})
    return <screen><dialog id="ask" aria-label="Save first?" onDismiss="stay">
      <button id="save" autofocus onPress="save">Save and quit</button>
      <button id="leave" onPress="leave">Quit</button>
      <button id="stay" onPress="stay">Keep playing</button>
    </dialog></screen>
  }
  // ...
}
```

The answer has to come with the first frame that shows the request, so call it from `view`. A second request closes the window whatever the game says, and so does one while the window is minimized or the game loads. Nobody is asked when the player signs out or shuts the computer down. The game keeps running behind the question unless the interface also sends `command("pause")`.

A `save` sent before the end is always written first. That holds for each way to close, also when both commands come from one press.

### A save that could not be written

A `save` can fail, for example without room on the disk. The player then holds it in memory: it can still be loaded, but is lost when the game ends. `u.game.persistence.error` gives the reason, whatever the slot, until a later save is written. Show it, so nobody relies on that save:

```jsx
{u.game.persistence?.error && <text role="alert">{u.game.persistence.error}</text>}
```

### After an error

When an error or a crash ended the last game, `u.game.hasSave` is true in the menu and `command("load")` goes on where the game stopped, so an ordinary **Continue** entry needs no change. That holds if there is no save, or if the last save belongs to the same run. If it belongs to another run, Continue still loads that save. `u.game.recovery` tells more: its `tick`, and in `continues` which of the two it is. A menu can offer the other run itself:

```jsx
{u.game.recovery && !u.game.recovery.continues && <button id="resume" onPress="resume">Go on where the game stopped</button>}
// in handle:
if(e.action==="resume")command("load",{slot:"recovery"})
```

The offer ends once a game was played and closed in order. If the game that was taken up fails again within a minute, or twice crashes before it goes on, Continue means the player's own save from then on. After a crash the last second can be missing, and the interface starts with fresh state. Only the desktop player does this. A page offers the recording as a download.

### Saves of another version

A save is the list of what the player did, and loading plays it again. A save of the same build opens at once, because the state at its last tick lies beside it. After an update of the game, **Continue** also tries a save that another version wrote. It opens if the same input leads to the same place here: the state of the game and of its scripts, and where everything is and which way it faces, must be exactly equal. What else the engine keeps may differ, for example after an update that remembers more about each contact. That is so after a change that this run never met, such as another menu, a new sound or a later level. It is not so once the update changes what happened in the run, for example how fast something moves or how bodies collide. So a patch that changes the balance ends a run that is under way, while [progress](progress.md) that is kept apart from it goes on.

A save that does not fit is never deleted, and the version that wrote it still opens it. `u.game.otherSaves` lists each save from another version, so a menu can say why **Continue** is missing. An entry has the `slot` and a `reason`: `version` if another version of the game wrote it, `damaged` if it can't be read. For `version` it also has the `tick`, the `build` that wrote it, and `refused`, which is true once this build tried it and it did not fit. The list holds up to 32 entries with the longest run first.

`u.game.hasSave` is true while the slot `local` has a save to open, also an untried one of another version. `load` takes the slot's own save first, then the longest one of another version. If that one does not fit, `hasSave` turns false and its entry is `refused`. No error is set. The player remembers this for the build, so it does not offer the same save again at the next start. After the next update it tries again. A new project's menu shows a line about a refused save. In an older interface, add one:

```jsx
{!u.game.hasSave && u.game.otherSaves?.some(s => s.refused) && <text role="status">Your saved game is from another version of this game and cannot be opened here.</text>}
```

Listing saves plays nothing, so the menu does not wait for it. The desktop player reads the files beside the running menu, so the list is empty for the first frames. Opening a save takes as long as the engine needs to simulate the run, whichever version wrote it. For ten minutes of play that was 7 to 32 seconds in three example games on a desktop PC, so expect one to three minutes for an hour. [The game goes on drawing meanwhile](#while-a-save-opens).

### While a save opens

A save of the same build is there at once. Any other plays through first, on the desktop on a thread of its own and in the browser in short slices between two pictures. The game that is there stands still, and the menu keeps working. Only the finished run replaces it, so turning back costs nothing: the game goes on as it stood, the save stays as it is, and it does not count as an attempt. The same goes for closing the game.

The engine shows this in a small panel with a bar and a **Cancel** button, which Escape and the controller's back button press as well. Its text follows `viewport.locale` in English, German, Spanish, French, Italian, Dutch and Portuguese, and is English otherwise. The game's style sheet does not reach it, and no handler hears of it.

To show it in the style of your game, read `u.game.opening`. While a view reads that, the engine's panel stays away. It is `null`, or a record with `kind` (`load` or `replay`), `slot`, and how far it is: `tick` of `ticks`. `command("cancelLoad")` turns back. A save that is there in the same moment wins, and the game goes on with it.

```jsx
{u.game.opening && <dialog id="opening" onDismiss="cancelLoad">
  <text role="status">Opening your save</text>
  <panel role="progressbar" min={0} max={u.game.opening.ticks} value={u.game.opening.tick}/>
  <button id="cancel" onPress="cancelLoad">Cancel</button>
</dialog>}
// in handle:
if(e.action==="cancelLoad")command("cancelLoad")
```

- A button that is pressed within 0.4 seconds after a save began to open does not turn back, on your own panel either. Whoever presses **Continue** twice does not mean the **Cancel** that came up in between. Escape and the controller's back button count at once.
- A second `load` of the same save changes nothing. Another `load`, `replay`, `start`, `restart` or `menu` takes its place.
- A `save` or `seek` that comes after a `load` is meant for the run that opens. It waits for it, and is dropped when the player turns back or the save does not fit.
- A `load` opens the newest save that the player holds. One asked for just before may not be among them yet. `u.game.lastSaved` changes once it is.
- In a network session the host decides about the run, so `load` does nothing there but say so.
- In the browser a single tick can't be interrupted. A cancel is heard after the slice that runs, about 25 ms, or after the tick if that takes longer. If the save is open by then, the game goes on with it.

### Window modes

Read `u.game.display` on each frame. Use `desktopWindow === true` to limit a settings page to native desktop windows. Show a selector when `windowModes` contains more than one choice. Translate `windowed`, `borderless` and `fullscreen` to **Windowed**, **Windowed fullscreen** and **Fullscreen**. Use `windowMode` for the current value. Disable the control while `windowPending` is true and show `windowError` if the host declined the request. A system shortcut can change the current value independently of the UI.

```jsx
function nextMode(d){
  let first=null, found=false
  for(const mode of d.windowModes){
    if(found)return mode
    if(first===null)first=mode
    if(mode===d.windowMode)found=true
  }
  return first
}
function handle(e,s,u){
  const d=u.game.display
  if(e.action==="next-mode" && d?.windowModes?.length>1 && !d.windowPending)
    command("windowMode",{mode:nextMode(d)})
}
```

A game opens in a window unless `presentation` in `ui/config.json` asks for another mode. That is only for the first start. What the player chooses counts from then on. Where a display has no exclusive full screen, `fullscreen` means `borderless`. Browsers ignore it.

```json
{ "version": 1, "presentation": { "window": { "mode": "borderless" } } }
```

The level behind the start screen lives although its game has not begun: plants and water move in the wind, clouds pass, and fires burn. A game that is paused stands still. With `"openingMotion": false` in `presentation`, the level behind the start screen stands still as well. Either way the game begins at its first tick, without a trace of the time before.

The [desktop player](native-player.md#moving-the-window-and-switching-modes) remembers successful changes per game. Browsers offer only windowed and fullscreen when the page has permission. Issue the command from a click, tap or key press. A delayed command can lose user activation. Escape or a browser control can exit fullscreen, and reloading the page starts windowed.

### Scene resolution, render scale, graphics settings and anti-aliasing

The official spatial players expose independent display and graphics settings on `u.game.display`. Everything is opt-in: a game that draws no settings menu runs automatically on hardware-detected tiers, adaptive render scaling, and shading relief. Read the current model after each change, and hide a selector when its capabilities are missing or contain only one option. The host owns these preferences, so changing them never adds a simulation input or alters a recording.

| Setting | Model | Command |
| --- | --- | --- |
| Quality preset | `quality` (`auto` or tier), `qualityModes` and live `profile` | `command("quality", {mode:"high"})` |
| Graphics groups | `graphics` (`shadows`, `ambientOcclusion`, `reflections`, `geometry`, `surfaceDetail`, `postProcess`, `bloom`, `motionBlur`, `depthOfField`, `tsrSharpening`, `customized`) and `graphicsOptions` | `command("graphics", {shadows:"medium", motionBlur:"off"})` |
| Reset graphics | `graphics.customized` | `command("graphics", {reset:true})` |
| Resolution | `outputResolution`, `outputResolutions` and actual `outputSize` in pixels | `command("outputResolution", {mode:"720p"})` |
| Render scale | `resolution` for the preference and `scale` for the live fraction | `command("resolution", {scale:0.5})` |
| Anti-aliasing | `antiAliasing` and `antiAliasingModes` | `command("antiAliasing", {mode:"fxaa"})` |
| Frame limit | `frameLimit` and live `targetHz` | `command("frameLimit", {hz:60})` |
| VSync (desktop) | `vsync` and `vsyncModes` (`on`, `adaptive`, `off` when supported) | `command("vsync", {mode:"off"})` |
| HDR output | `output.requested` and live `output.mode` | `command("output", {mode:"hdr"})` |
| Sun shadow cache | `shadowCacheMiB` (`"auto"` or MiB) | `command("shadowCache", {mib:16})` |

**Quality** takes `auto`, `mobile`, `compact`, `standard`, `high` or `ultra` on both desktop and web. `auto` [chooses from the graphics card](graphics-memory.md#the-tier) on desktop or device heuristics in the browser. Changing tiers reconnects the renderer, so the picture is briefly held, and resets custom `graphics` overrides back to `"auto"` (pass `keepOverrides: true` to preserve them).

**Graphics groups** let players tune individual subsystems on the next frame with no renderer reconnect. Every field defaults to `"auto"`, deferring to the active tier and automatic shading relief:

- `shadows` (`auto`, `low`, `medium`, `high`): controls shadow cascades, sun detail cascade, soft sun/local shadow filtering, and local shadow maps.
- `ambientOcclusion` (`auto`, `off`, `low`, `high`): disables horizon AO or selects 12-tap (`low`) vs 24-tap (`high`) sampling (bounded by Compact/Mobile).
- `reflections` (`auto`, `low`, `medium`, `high`): controls traced mesh reflections, glossy pass, and glass refraction.
- `geometry` (`auto`, `low`, `medium`, `high`): scales clustered mesh LOD error (`3.0×`, `1.75×`, `1.0×`).
- `surfaceDetail` (`auto`, `low`, `medium`, `high`): controls parallax occlusion, displacement, decals, subsurface scattering, hair strands, layer blending, wrinkles, and anisotropy.
- `postProcess` (`auto`, `low`, `medium`, `high`) plus individual toggles `bloom`, `motionBlur`, `depthOfField`, and `tsrSharpening` (`auto`, `off`, `on`, or boolean): individual toggles take precedence over `postProcess` when not `"auto"`.

Explicit per-group overrides take precedence over automatic shading relief while leaving untouched `"auto"` groups free to adapt dynamically. A feature outside the active tier's ceiling (such as mesh tracing on Compact or bokeh DoF on Mobile) is never forced on.

**Resolution** sets the scene output before compositing the UI. The default `auto` follows the profile limits. `native` fits the available surface up to the device limit (16,384 px). The host also offers heights from 540p through 4320p below the available height, preserving viewport aspect ratio. A smaller window temporarily limits the output and retains the selected mode for when the window grows again. Use `outputSize` to label the actual dimensions. The OS window, UI, hit testing and pointer coordinates stay on their original grids.

**Render scale** applies inside that output. At 1280 × 720, `0.5` shades a 640 × 360 scene. Use `"auto"` for adaptive scaling or a numeric fraction from 0.46 through 1. Mobile applies its device budget to the internal grid.

**Anti-aliasing** defaults to `tsr` for temporal reconstruction. `fxaa` smooths edges from the current frame and `off` skips edge filtering. Both spatial modes use bilinear scaling when needed, without projection jitter, sampled history or TSR sharpening. Switching back to TSR resets history. Authored render targets and offline film keep their own sampling settings.

**VSync** reconfigures the desktop swapchain immediately without rebuilding pipelines (`on` = FIFO, `adaptive` = FIFO-relaxed when supported, `off` = Immediate or Mailbox when supported). Browsers always composite via VSync and report `vsyncModes: ["on"]`.

Desktop remembers the choices per game (`game.renderer.*` in the player data folder). Browser storage is local to the origin. A browser that blocks storage still applies the change to the current session. To check the result in a stock player inspection, compare `display` with `metrics.graphics.shading` and `metrics.graphics.upscaling` after a fresh sample.

### Modifier keys and clicks

In `game.play.controls` or `presentation.controls`, use `Control`, `Shift`, `Alt` or `Meta` for either side. Append `Left` or `Right` for a particular key. The aliases `Ctrl`, `Option`, `Command` and `Cmd` work with the same suffixes. `ui.bindings` returns the canonical names.

```json
{"actions":[
  {"id":"sprint","key":"Shift"},
  {"id":"inspect","key":"KeyI","mouse":0},
  {"id":"remove","key":["Option+Mouse0","KeyB"]},
  {"id":"mark","key":"Control+Shift+KeyK"},
  {"id":"map","key":"MetaRight"}
]}
```

Use `+` between modifiers and a trigger. A trigger can be a physical key or `Mouse0` through `Mouse4` (left, middle, right, back, forward). Use the same strings in axis directions and remaps. A key array offers alternatives. Numeric `mouse` and controller `button` assignments keep their existing meaning.

Hold the modifiers first. The matching binding with the most modifiers wins for that trigger. In this example an ordinary left click inspects, and Option-click removes. Releasing the trigger or a required modifier ends that action. A separately bound modifier stays active while held. Shift still permits plain movement keys. Control, Alt and Meta require an explicit match on a keyboard trigger, so a plain `KeyQ` binding ignores Command+Q. System and browser shortcuts take precedence and may consume a combination.

When `command("rebind", {ref:"mark+", listen:true})` is listening, tap and release a modifier to assign that side, or hold modifiers and press a key or click to assign an either-side combination. Escape cancels. Backspace restores the default. Use `ui.bindings` with a proposed `remap` to check for conflicts. For example, `Alt` and `AltLeft` cannot claim the same physical key for different actions.

For a handled UI click, read `e.detail.alt` in `onPointerDown`, `onPointerUp` or `onPress`. Key, pointer, drag and wheel handlers receive the event's `shift`, `ctrl`, `alt` and `meta` flags. On pointer events `control` still means Control **or** Command. Use `ctrl` for Control alone and `meta` for Command alone. The interface gets the first chance to handle a free pointer. Only unclaimed clicks reach gameplay bindings.

Run `scripts/with-env node tests/e2e/modifier-input.mjs` to check an exported game in Chromium. Set `DESKTOP_PLAYER` to the native player executable to run the same game in a desktop window too.

### Mouse cursor and relative look

A visible cursor becomes a hand over buttons, links, options, tabs, switches and sliders and over anything with `onPress`, a text beam over fields, and a grabbing hand over what can be dragged. Text and pictures inside a button count as the button, and a disabled one keeps the arrow. Choose another with the `cursor` style, which also covers the elements inside: `auto`, `default`, `pointer`, `text`, `grab`, `grabbing`, `move`, `crosshair`, `not-allowed`, `wait`, `progress`, `ew-resize`, `ns-resize`, `nwse-resize`, `nesw-resize` or `none`. Browser and desktop players follow it.

Set `controls.cursor` in the project’s gameplay controls or in `presentation.controls`. A supplied presentation map replaces the gameplay map. Inspect the compiled choice with `ui.bindings` and discover the contract with `ui.schema`.

| Mode | During gameplay |
| --- | --- |
| `visible` (default) | Use a free cursor for selecting units, menus or pointing. |
| `hidden` | Hide the cursor over the game surface. Screen coordinates still work. |
| `captured` | Request [Pointer Lock](https://developer.mozilla.org/en-US/docs/Web/API/Pointer_Lock_API) on a real mouse or keyboard gesture. Hide the cursor and read relative movement across screen edges. Set `look:true` to route it into `lookX` and `lookY`. Add [`lookDelta:true`](presentation.md#input) for tick-based displacement on `lookDX` and `lookDY`. |

```json
{"cursor":"captured","look":true,"move":true,
 "actions":[{"id":"inspect","key":"KeyE","mouse":0}]}
```

```js
// From a portable JSX event handler
command("cursor", {mode:"hidden"})                  // change for this play session
command("cursor", {mode:"captured", persist:true})  // remember for this game in this browser
command("cursor", {mode:"default", persist:true})   // forget the preference
```

For viewport controls, request capture only for the duration of a mouse drag.

```js
// In the onPointerDown handler of a panel with onDrag and onPointerUp
if(e.detail.button===2)command("cursor", {mode:"captured", untilRelease:2, onLoss:"cancelDrag"})
```

Pass the held button number (0 through 4). While captured, the panel's drag and release events use a continuous `e.detail.point` that can move beyond the viewport. The matching button release restores the previous cursor mode and keeps other keys held. A quick tap that ended before the request, a denied lock or a missing gesture leaves the usual pointer routing in effect. This option cannot be persisted. Escape, loss of focus and pause end the capture. Clear any gameplay drag state when resuming because an interrupted drag can end without an up event. Use persistent capture with the look axes for first-person controls.

The single-player controls sheet cycles through the available modes. Pause, a modal interface, text editing, lost focus and the result screen restore the cursor. By default, Escape or loss of an acquired lock pauses play. For a temporary viewport drag, `onLoss:"cancelDrag"` releases the gesture and held controls if focus or capture is interrupted. This lets an editor camera keep running. A delivered Escape key, a hidden window or a disconnected active controller still pauses play. The option requires `untilRelease` and cannot be persisted. Resume from a player gesture to capture it again. A denied or unavailable request falls back to `hidden` for that play interval. Only the browser can grant pointer lock. Touch alone never requests a lock. Instead, a touch drag on the game surface supplies the look levels, measured per finger. A finger that comes down on an interactive node, such as a game's own `Hold` button, operates that node and never turns the view. The multiplayer player keeps this choice local to the seat, releases for its session dialog and never pauses the host. A seat without the look axes of a shared look map defaults to a visible pointer. Seat overrides end on disconnect.

Read `ui.game.cursor` in a view or `input.cursor` in an attached runtime. `mode` is the requested policy. `actual`, `locked`, `supported`, `pending`, `attempts` and `error` describe the platform. A captured mouse supplies relative look displacements on committed steps. Recordings preserve the gameplay inputs and leave platform cursor ownership local.

## Controls for menus, inventories and chat

These controls extend the same JSX and CSS. The author still owns every value and draws every control. The engine owns focus, keys, pointers, the popup and the accessibility roles. Each one takes D-pad and Tab focus, works on a [world-space surface](#perspective-controls) and follows text scale. `ui.schema` lists them under `controls`.

### Multi-line text

`textarea` is a wrapping, scrolling `input`. It shares the controlled `value`, `onInput`, `onSelect`, `placeholder`, the grapheme selection model and the 4 KiB limit.

```jsx
<textarea id="note" aria-label="Journal" value={u.state.note} onInput="note"
          style={{width:520,height:160,lineHeight:1.4}}/>
```

| Input | Effect |
| --- | --- |
| Left, Right | One grapheme. With Control, one word. |
| Up, Down | One visual line, keeping the horizontal position across short lines. |
| Home, End | Start and end of the visual line. With Control, of the whole text. |
| Page Up, Page Down | One field height. |
| Shift with any of these | Extends the selection. |
| Enter | Inserts a line break. Control+Enter sends `onSubmit`. |
| Press, drag, Shift+press | Places the caret and extends. A second press selects the word, a third the line. |
| Wheel | Scrolls. The next caret movement brings the caret back into view. |

Set `submit="enter"` for a chat box: Enter submits and Shift+Enter breaks the line. Tab always moves focus. The field scrolls vertically to keep the caret visible and clips its text. Lines wrap at word boundaries, and a word wider than the field wraps between graphemes. `\r\n`, `\r` and the Unicode line separators become `\n`.

Movement is logical. In a right-to-left paragraph Left moves forward through the text, as in a single-line field. Mixed-direction lines are highlighted per visual run. At a soft wrap the caret has two positions for one offset. `selection.upstream` says it sits at the end of the upper line. IME preedit is drawn in place across lines, and the platform text entry is marked multi-line.

Inspect `row.selection.line`, `lines` and `upstream` beside the single-line fields. Pointer tests set `clicks` to 2 or 3 on `pointerdown` for word and line selection. A line height in pixels does not grow with `textScale`. Use a unitless `line-height` so lines follow the text.

### Select

`select` shows the current choice and opens a list of `option` children. It is controlled: `onChange` receives `detail.value`, `previous`, `index` and `label`.

```jsx
<select id="quality" aria-label="Quality" value={u.state.quality} onChange="quality">
  <option value="low">Low</option>
  <option value="high">High</option>
  <option value="ultra" disabled>Ultra</option>
</select>
```

```css
select { width:240px; height:40px; padding:0 12px; align-items:center; background:#25303c; }
listbox { background:#25303c; max-height:200px; overflow:auto; }
option { height:36px; padding:0 12px; align-items:center; }
option:focus { background:#e5c689; color:#141a22; }
option:selected { font-weight:700; }
```

Enter, Space or controller Accept opens the list. Arrows, the D-pad, Home, End, Page Up and Page Down move the highlight, which `option:focus` styles. Enter or Accept chooses, Tab chooses and moves on, and Escape or Back closes without a change. Typing letters jumps to the option that starts with them. Repeating one letter cycles through its matches. With the list closed, Up, Down, Home and End change the value directly and Alt+Down opens it. A press or tap opens the list, a press on an option chooses it, and a press anywhere else only closes it.

The engine adds the nodes `id/value`, `id/list` and `id/option0`… while open. Give the select children of its own, other than options, to draw the face yourself. The list is positioned under the select, flips above it when there is no room below, and is not clipped by scrolling ancestors. Override `listbox` rules to place it elsewhere. A select holds up to 256 options. The roles are `combobox`, `listbox` and `option`, with `expanded`, the value text and the highlighted option reported to assistive technology.

### Tabs

`tabs` holds `tab` children. A `tabpanel` names its tab list and value and is laid out only while that tab is selected. Write the `tabs` element before its panels in the tree.

```jsx
<tabs id="pages" aria-label="Settings" value={u.state.page} onChange="page">
  <tab value="video">Video</tab>
  <tab value="audio">Audio</tab>
</tabs>
<tabpanel tabs="pages" value="video">…</tabpanel>
<tabpanel tabs="pages" value="audio">…</tabpanel>
```

`onChange` receives `detail.value`, `previous`, `index` and `tab`. The list is one tab stop. Left and Right move along it and select, wrapping at the ends. Home and End jump. The D-pad moves the same way but leaves the list at its ends. A press or tap selects. `TabPrevious` and `TabNext`, the controller shoulders in the browser, change tab from anywhere on the screen and move focus to the tab. Set `orientation="vertical"` for Up and Down, and `activation="manual"` to move focus with the arrows and select on Enter. Style the active tab with `tab:selected`. A list holds up to 64 tabs. Roles are `tablist`, `tab` and `tabpanel`. Each tab reports the panel it controls and each panel takes its tab's name.

### Dialogs

A `dialog` is modal. While it is mounted, focus, the pointer and the reading order stay inside it. Focus starts on its `autofocus` control or its first one. When it unmounts, focus returns to the control that opened it. Dialogs nest, and each restores its own opener.

```jsx
{u.state.ask && <dialog id="confirm" aria-label="Empty the pack?" backdrop onDismiss="keep">
  <panel id="sheet">
    <text>This drops everything you carry.</text>
    <button id="keep" autofocus onPress="keep">Keep it</button>
    <button id="empty" onPress="empty">Empty</button>
  </panel>
</dialog>}
```

`onDismiss` is a request to close. `detail.reason` is `escape`, `back` for the controller, or `backdrop` for a press outside the dialog. The handler decides whether to close by changing its own state. A dialog with `onDismiss` receives Escape and Back before the game's hot keys. With `backdrop`, a press on the dialog's own surface also counts as outside, which suits a full-screen scrim around an opaque sheet. The press that dismisses reaches nothing else. A dismissal goes to the innermost dialog only. Use `role="alertdialog"` for an interruption.

### Drag and drop

A `draggable` element is the source. A `dropTarget`, or any element with `onDrop`, receives.

```jsx
function Slot(p){
  return <button id={"slot-"+p.index} value={p.index} draggable={!!p.item}
      dragKind="item" dragData={{index:p.index}} dropTarget accepts="item" onDrop="move">
    {p.item||""}</button>
}
function handle(e,s){
  if(e.action==="move"){
    const from=e.detail.data.index, to=e.value
    const held=s.bag[from]; s.bag[from]=s.bag[to]; s.bag[to]=held
  }
}
```

A pointer drag starts after 4 pixels of travel and a touch drag after 10. A shorter press is still a press, so a draggable button keeps its `onPress`. Once a drag has started, releasing never presses. The nearest element at or above the pointer that is a drop target and accepts the source's `dragKind` is the candidate. `accepts` is one kind or a list. A target without it takes anything. An element never receives itself.

| Event | Sent to | Detail |
| --- | --- | --- |
| `onDragStart` | source | `from`, `kind`, `data`, `input` |
| `onDragEnter`, `onDragLeave` | candidate | `from`, `to`, `kind`, `data` |
| `onDrop` | candidate | `from`, `to`, `kind`, `data`, `point`, `fraction`, `input` |
| `onDragEnd` | source | `from`, `to`, `dropped` |

`data` is the source's `dragData`, or its `value`. `fraction` is the landing position inside the target from 0 to 1 on each axis, measured on the surface for a world-space panel. Use its second number to insert before or after a list row. `input` is `pointer`, `touch`, `xr`, `keyboard` or `gamepad`. A drop reaches one handler: the nearest `onDrop` at or above the candidate. A release with no candidate sends `onCancel` and an `onDragEnd` with `dropped:false`.

The keyboard and controller do the same work without a pointer. Enter, Space or Accept lifts the focused source when pressing it would do nothing else. `Grab`, the controller X button in the browser, or Shift+Enter lifts a source that has its own press. The item then travels with the focus. The same keys drop it on the nearest accepting target at or above the focused element, and Escape or Back puts it back. Where nothing accepts it the item stays in hand. Make empty slots focusable, for example as buttons, so they can be reached.

Style the two ends with `:dragging` and `:dragover`. `ui.drag` and `ui.over` hold their ids in `view`, with `ui.pointer` for drawing a follower. The engine draws no drag image. The accessibility tree reports `grabbed` on the source and a drop effect on every target while something is held. Drop targets inside a virtual list exist only while mounted.

### Directional focus in grids

Tab order is linear. It includes what is scrolled out of sight: Tab, the arrows and the D-pad scroll the next element into view and focus it. Mark a container `spatial` and the arrows and the D-pad move by position among the focusable elements inside it: the nearest one in that direction, preferring the same row or column. Groups nest. From the edge of an inner group, focus continues into the group around it, which is how a bag and an equipment column sit side by side. Up and Down past the outermost group continue in tab order. Left and Right stop at its edge. Tab is unchanged.

```jsx
<panel id="bag" spatial style={{display:"grid",gridTemplateColumns:"repeat(4,72px)",gap:6}}>
  {u.state.bag.map((item,i)=><Slot index={i} item={item}/>)}
</panel>
```

### Rich text

Inside `text`, `heading`, `label` and `status`, the elements `span`, `icon` and `br` are inline. They become runs of one shaped, wrapped paragraph and never boxes.

```jsx
<text id="price">You need <icon src="coin" alt="coins:"/> <span class="gold">30 gold</span>
  and <span style={{fontSize:24,fontWeight:700}}>luck</span>.<br/>Come back tomorrow.</text>
```

```css
.gold { color:#ffcc55; font-weight:700; }
```

A span takes part in the cascade by tag, class, id and ancestors, and inherits from the text around it. It can set `color`, `font-size`, `font-weight`, `font-family`, `letter-spacing`, `text-transform` and `opacity`. Spans nest up to 8 deep. Box properties on a span are ignored. Runs share one baseline, and the tallest run on a line sets that line's height. Direction, wrapping and alignment come from the containing element, and bidirectional runs are ordered across span boundaries.

`icon` draws a packaged image from `images`, one em of its own `font-size` tall and in proportion. `tint` paints it with the text colour. Its `alt` is read in place of the image. The element's accessible name is the plain text of all its runs. A paragraph holds up to 256 runs. Inspect `row.runs` for each run's text, colour, size, weight and family, and `row.lines` for line sizes. An element whose children include a box keeps the old behaviour, and editable fields are plain text.

### Text scale, contrast and reduced motion

`textScale` multiplies every font size, including spans, options and editors. The settings `contrast` and `reducedMotion` come from the platform or from `command("settings",{…})`. In the browser both start from the system preferences. Reduced motion disables transitions and animations. With contrast, the engine draws text selection as a solid band chosen against the text colour. Everything else is the author's, through media queries:

```css
@media (prefers-contrast: more) { tab, .slot, button { border:2px solid var(--ink); } }
@media (prefers-reduced-motion: reduce) { .toast { animation:none; } }
```

### Example screen

[Camp](../tests/fixtures/toolkit.ui/game.jsx) is one screen that uses all of the above, with [its stylesheet](../tests/fixtures/toolkit.ui/game.css) and [configuration](../tests/fixtures/toolkit.ui/config.json). Tabs switch between a pack, a journal and options. The pack is two `spatial` grids of draggable slots. The journal is a `textarea`. The options are two selects that raise platform settings for text size and theme. Labels use spans and an inline icon, and emptying the pack asks first in a dialog with a backdrop. Its stylesheet restyles for more contrast, reduced motion and narrow screens. Import one image as the `coin` icon, then stage the three files with `ui.set`.

[A test](../packages/interface/src/text_editing_xr_tests.blood) drives that source with pointer, touch, keyboard and controller events.

### Compiled Venom menus (`venom:<pkg>`)

Instead of bundling JSX in `ui/game.jsx`, an interface can set `"entry": "venom:<pkg>"` in `ui/config.json` (with no `ui/game.jsx` / `pkg.code`; mixing both is rejected) and implement `view(game, frame, state) -> Vec<interface.Piece>` and `handle(event, game, frame, mut state) -> Vec<std.json.Value>` in a pure-Venom (`caps: []`) package placed under the project (e.g. `menu/package.blood` or `packages/<pkg>/package.blood`, with **zero `link.json` required** — or explicitly declared under `menu: { "package": "<pkg>", "namespace": "<ns>" }` in `link.json`):

- **Development hot-reload (`pe play --edit` / `psychoengine-player`, with optional `PE_DEV_GAME` / `--dev-game` override):** On the stock unlinked desktop player, `DevLink.discover` automatically discovers the local `package.blood` matching `ui/config.json`'s `"entry": "venom:<pkg>"` (alongside single-file `scripts/`, multi-file `scripts/`, or multi-package gameplay), and `pe_script.compile_dev_menu` compiles only the menu package closure into a BLAKE3-cached incremental `cdylib` (`pe_script.MenuLibrary`) bridged into pure-Venom `packages/pe-menu` (`caps: []`, zero FFI / `std.Storable` / Wasm32-clean) via `pe_menu.DynamicMenuHost`. Saving an edit to any menu `.blood` file hot-reloads the menu `cdylib` in place, preserves `UiScriptRuntime.state`, leaves gameplay ticks untouched, and retains the previous menu `cdylib` in one rollback slot so runtime traps or mount errors revert cleanly without leaking handles or restarting the game.
- **Production static linking (`PE_LINK_GAME`):** `scripts/link_game.py` accepts either the project directory (auto-discovering the convention menu package) or an explicit `link.json` and statically links the exact same menu package into `packages/pe-menu/src/linked.blood` for zero-import Wasm32 and native release players. Static `PE_LINK_GAME` entries always take precedence over dynamic dev menus.

## Verification and updates

Use `ui.test` to supply `viewport`, `model` and a time-ordered `inputs` array. A supplied `run` binds the committed world at its pinned revision, including SDK state and the camera. Inspect `sample.tick`, `sample.digest` and `sample.alpha`. A provided `source` tests an edit in isolation. A `snapshot` restores interaction state. This call neither advances the run nor commits emitted commands. The returned draw list and semantic tree are headless results. Depth and final pixel colors require the live renderer.

For the presented frame, attach to a development instance and call `runtime.ui` or `runtime.capture`. Each portable tree includes a `stamp` with the renderer frame, tick, sequence and run identity. Use a single capture for a synchronized image and tree. The separately sampled DOM mirror in `runtime.ui` can lag a presentation by one frame. Each route in `ui.trace` records the target and bubble path. Handled routes identify each recipient, action and JSX location. Inspect `input.devices` for recent physical controls, `input.trace` for normalized levels and pulses, and gameplay state for the result. Device metadata is local diagnostics. Exported recording files carry the simulation ledger.

Input and `ui.reload` need a control attachment. Build the replacement revision first. A candidate must accept the existing state version, activate its current screen without issuing commands and fit the atlas and draw budgets. Invalid candidates leave the prior view unchanged. A running development player retains one previous interface. If a handler, layout or resource fails after mounting, the player drops the failed batch, restores the interface at the swap boundary, clears active captures and draws the current committed world. Inspect `ui.rejectedEdit` for the reason, affected package IDs and triggering JSX action when available. Earlier committed gameplay effects stay committed. Switching between planar and spatial rendering needs a new player.

### Images and letters in graphics memory

**Images** share one texture. Packaging and the player pack them with a one-pixel border into the smallest size that fits: up to 2048 texels the sides are powers of two, and beyond that they grow in steps of 128 to at most 16384 (4096 for a game with `game.budgets.target:"web"`). An interface without images has a texture of one texel. `draw.atlas` in `ui.test` and in the live report gives the size and `draw.atlasPixels` the texels in use. Changing screens keeps the texture, and replacing a package can change it.

**Letters** have pages of 2048 × 2048 texels with one byte each (4 MiB), so images take no room from them. A glyph is stored once for each font, size and blur, when a screen first shows it. An ideograph takes about 0.3 KiB at 16 px and 2.3 KiB at 48 px, in physical pixels.

- Up to 4 pages fill before anything has to go. Then glyphs make room that the last 240 changed frames did not show, the longest unused first.
- If that is not enough, the pages grow to at most 16 (64 MiB). Pages that are no longer needed go again, one every 240 changed frames.
- A screen with 5,000 different ideographs in 16 px and 24 px, 10,000 glyphs in all, takes 2 pages at pixel ratio 1 and 5 at 2. Its first frame takes about 50 ms, because every letter has to be laid out and drawn, and later ones 1 to 2 ms.
- Lines that are scrolled out of sight take none.
- The outline of a letter is read when it is first drawn. So a font with tens of thousands of glyphs opens in about 30 ms, nearly all of it for unpacking, and takes little more memory than its file.

`draw.glyphPages` and `draw.glyphPixels` give the pages and the texels in use, and `draw.glyphs` the number of glyphs.

### Text lost to full pages

What one frame shows has to fit into 16 pages, and a glyph with its border into one. If a screen needs more, letters vanish from it while the layout, labels and semantic tree stay complete. That takes very large type in many sizes: at 300 physical pixels a page holds about 100 letters. A screen can pass at pixel ratio 1 and lose text at 3.

`build.create`, `pe export` and `qa.check` lay the interface out at pixel ratios 1, 2 and 3 and warn about each screen that would lose draws. A build still succeeds and carries one warning for all screens in `result.warnings`. `qa.check` has one for each. An interface that fits adds nothing to the result. For example:

```json
{"severity":"warning","kind":"ui_dropped_draws","target":"ui",
 "message":"Screen 'controls' in phase 'menu', opened with open-settings then open-controls, loses some of its 155 draws: 35 at pixel ratio 3. At pixel ratio 3 its largest glyph without room needs 811 x 989 texels, and the largest free space is 640 x 992. …",
 "count":1,
 "screens":[{"phase":"menu","screen":"controls","opened":["open-settings","open-controls"],"draws":155,"dropped":{"1":0,"2":0,"3":35},
  "unfit":{"3":{"glyph":[811,989],"free":[640,992]}}}],
 "text":{"pages":16,"page":[2048,2048]}}
```

`unfit` gives the largest glyph that found no room on that screen and the largest free space that was left, as width and height in texels with the one-pixel border. Use fewer and smaller sizes on one screen, or show less at once. `ui.test` reports the same values in `draw.unfit`, and leaves the field out when every glyph has a place. To repeat one screen, call `ui.test` with the listed `phase` in `model`, `viewport:{pixelRatio:3}` and an `activate` input for each control in `opened`, then read `draw.dropCount`.

The check starts from each player phase at 1280 × 720 and presses up to 64 controls per phase, at most four deep. All phases get the project's opening state. Only `qa.check` plays a second first and gives what the rules show then to `playing`, `paused` and `result`. It opens a compiled menu as well, which `build.create` and `pe export` do not. Use `ui.test` with a `run` or your own `model` for screens that need more progress, world-anchored text, other window sizes, themes, languages or larger text. The web player draws at a ratio of at most 2. The desktop player uses the display's own ratio.

## Browser verification

These tests used pair 161, Chromium 147.0.7727.15 and two builds authored on separate revisions of one blank project. The host and Wasm stayed unchanged throughout the test.

| Build | Observed behavior |
|---|---|
| Folio `c8873b5fa95d3c44e51b` | The opening menu led into a 120-item collection. A pointer drag packed volume 2. A wheel scroll revealed volume 93, followed by controller traversal to 94. A failed replacement and a late handler exception preserved selection and scroll. The HUD reported the west reply and one committed stamp. |
| Folio, narrow viewport | The German label fit at 460 × 800 and 1.08 text scale. The right-to-left preview reversed the control positions and respected safe areas. |
| Perspective ticket `e6d5761a8f1f1b73219f` | A projected button received a physical click and updated the HUD. Of 11,687 green fill pixels in the always-visible pass, 7,316 disappeared behind the box at the same pose. The export verified 19 raw files, 19 gzip payloads and three Brotli payloads. |

Before the projection fix, two frames of a stationary ticket in build `000d2f8affda9d143321` differed by up to 0.711 logical pixels on one axis. The corrected live test observed all eight distinct camera jitter offsets with maximum corner movement of 0.000062 pixels. The shader test checks both pipeline variants and the packed buffer layouts.

`render.capture` with `interface: "composite"` or `"layer"` draws the packaged interface over a replayed tick, and [films](cinema.md#the-players-interface) take the same option. Both preview workers draw it. A clip takes `composite` only. A planar project's picture is its interface, so its captures always show it.

## Repeat the checks

```sh
./scripts/with-env venom test --release packages/interface/src/interface_tests.blood packages/interface/src/widgets_groups_input_tests.blood
./scripts/with-env venom test --release packages/interface/src/text_editing_xr_tests.blood packages/pe-menu/src/runtime_tests.blood
./scripts/with-env python3 -B tests/e2e/ui_trial.py --engine target/release/engine
python3 scripts/author.py tests/fixtures/folio.venom --out target/folio-example --browser
```

Use a fresh output folder and the local Chromium environment. The last command creates [Folio](../tests/fixtures/folio.ui/game.jsx) from the blank template with an [authoring program](../tests/fixtures/folio.venom): an animated menu, a virtual inventory, drag and drop, dialogue and a HUD. [panel-check.venom](../tests/fixtures/panel-check.venom) runs the same way. It lowers JSX, tests and restores a headless projected click and seals the edit. See [the planar renderer](planar.md) for UI-only projects and batched 2D worlds.

[text-field.venom](../tests/fixtures/text-field.venom) authors a fresh field. In an earlier check, 20 device events were replayed through the CLI and the snapshot was restored over MCP. Its browser pass compared rendered selection pixels, Unicode keyboard edits, IME replacement, tab focus and the final UI digest against those events.

`ui_trial.py` imports one icon, stages [Camp](../tests/fixtures/toolkit.ui/game.jsx) with `ui.set` and replays 47 device events through `ui.test` in stages, each from the previous snapshot. It checks roles, the drag results for pointer, touch, controller and keyboard, the three dismissal reasons, a multi-line edit with an IME commit and a right-to-left paste, both selects, and that nothing overflows under contrast, 1.5 text scale and a narrow scaled view. On 2026-12-18 a browser pass ran the unmodified export with a real mouse drag, a touch drag sent through the debugging protocol, a virtual controller, the keyboard and a Chromium IME. It compared rendered pixels for the gold span, the lit drop target, the multi-line selection and the theme change, and read the ARIA mirror for the tab, grabbed and multi-line states. It passed in Chromium 147.0.7727.15 on WebGPU. The bundled font has no Han glyphs, so the committed `明` is drawn as a missing-glyph box in the journal. Its value is checked through the state. No screen reader or physical controller took part.

An earlier browser test of the panel included a virtual controller injected through the Gamepad API. It exercised connection while Accept is held, directional focus, a slider, a switch, disconnection, reconnection, neutral input and a fresh Accept edge. Its Chromium IME test commits `你` and checks that the value returns from the portable state after a focus change. The bundled test fonts do not cover all scripts. The narrow right-to-left capture verifies layout using fallback English strings. A separate mixed Hebrew, Latin and Arabic sample checks missing-glyph reporting.
