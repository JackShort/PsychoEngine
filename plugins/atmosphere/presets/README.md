# Weather direction from project data

Use the same guest for both examples. `harbour.json` moves a squall 480 metres in 20 seconds. `mountain.json` holds a cloud bank in place as the wind reverses. `thunder.json` is an original sound graph built from filtered noise. The JSON and Psychoscript files are editable project inputs. Changing a preset needs no guest compilation.

## Save and inspect a preset

Read `library.psy` and `project.psy` as text. Concatenate them in that order and send the resulting program to the public `script.run` operation. Pass each row as its `input` and use a fresh request key for each operation. The example uses a project with an ordinary object for `game.play.state`. A project with a strict state schema must also declare the book and choice in its own schema.

| Input | Effect |
| --- | --- |
| `{action:"save",data:harbour}` | Store the parsed JSON in a project revision. The first preset becomes the selection. Use `replace:true` to replace an existing name. |
| `{action:"copy",name:"harbour",to:"breeze"}` | Copy the full preset to an independent name. |
| `{action:"patch",name:"breeze",section:"region",fields:{rain:0.2}}` | Set named properties and increment the preset version. |
| `{action:"inspect",name:"breeze"}` | Read the complete stored data. Add `tick:601` to evaluate the project tracks at that instant. |
| `{action:"select",name:"breeze"}` | Select the edited copy for the next run. |
| `{action:"list"}` | Read the selected name and a sorted list of versions. |

The authoring entry updates only the initial play state in a single `scene.patch`. The stored fields are `weatherBook` and `weatherChoice`. A rejected edit leaves the previous revision intact. Use `workspace.sync` for a materialized project copy. Save the complete JSON under a new name to replace a collection of tracks or strikes.

## Run the direction

Start with `play.sdk.version = 1`, `play.state.storm = {}` and `play.audio.graphs.thunder` set to the parsed sound graph. Resolve the installed flag from the project's `game.play.plugins` when authoring. Prepend `library.psy` and the literal installed flag to the world script. An illustrative handler follows.

```js
return {step(f){
  const s=f.state
  const data=s.weatherBook[s.weatherChoice]
  const listener=[18,11,29]
  const w=weatherDirect(f,data,s.storm,listener,installed,
                        {flashGain:s.dimmed?.08:1,effects:63,layers:1})
  s.reading=w.sample
  if(w.strike)s.lastStrike=w.strike
  return {state:s,camera:{eye:listener,target:[0,6,-18],fov:49}}
}}
```

The first tick sends configuration, region, precipitation, cloud and surface bindings. Later ticks send the changed fields only. For example, a moving region emits a centre edit with mask 8192. Passing two layers adds the independent upper cloud. Changing back removes it. Keep one layer unless the measured profile permits two. The optional final argument accepts `flashGain`, `layers` and the six-bit `effects` mask. An absent installation reads core atmosphere at the same point and marks the guest and its vector wind unavailable.

Commands receive acknowledgements on the next tick. The helper counts rejections, records `lastError` with the method, tick, guest code, field key and limit, stops issuing changes and requests withdrawal. A missing acknowledgement is code −1 and a missing confirmed strike is −2. Invalid wire values can fail the engine schema before an acknowledgement. Inspect the failed tick through the engine and correct the project data. Run `weatherCheck` once when editing to reject malformed tracks, unsupported domains and duplicate strike IDs early.

## Tracks and timing

World positions are XYZ metres with positive Y up. Wind and gust are velocities in m/s. Extinction is in inverse metres. The fixed clock runs at 60 Hz. `region.center` is the volume centre. `cloud.center` is its base, with half-width, full thickness and half-depth in `extent`. The bank spans Y 36 to 84 m. The defaults leave scalar wind unpublished. Full vector fields remain available through typed queries.

`weatherFrame(data,tick)` evaluates the intended project controls. Use `sample` and `field` on the guest for the committed local and published values. Reading tick 602 in the game observes the command at 601. A track declares its section, start tick, duration in ticks, easing and edited fields. Author tracks in start order. Later tracks interrupt only their named fields, using the evaluated value at the new start. Use `ease:"linear"` or `"smoothstep"` with positive duration. A cut has duration zero. A discrete key from `data.discrete` or a rotation requires an absolute `switchTick` within the track. Switch cloud identity by changing `cloud.id`, which removes and recreates its binding.

```json
[
  {"section":"region","start":1,"ticks":120,"ease":"linear","fields":{"rain":1}},
  {"section":"cloud","start":21,"ticks":40,"switchTick":44,"ease":"smoothstep","fields":{"shape":4,"density":0.29}},
  {"section":"region","start":61,"ticks":60,"ease":"linear","fields":{"rain":0}},
  {"section":"region","start":79,"ticks":0,"ease":"cut","fields":{"hail":0.42}}
]
```

For an initially dry region this gives rain 0.5, 0.25 and 0 at ticks 61, 91 and 121. Alternatively, queue the guest's own timed edits for a region or cloud with `weatherTransitions("region",1,{rain:1},120,"linear")`. Submit the returned rows through `plugin.request(uniqueKey,row.name,row.args)`. Check each receipt the next tick. Give each field one writer. An explicit patch interrupts a guest curve for that field. The proof game exercises both the numeric interruption and an independent hail cut on the guest.

An optional `flow` object with `axis`, `radius`, `radial`, `swirl` and `falloff` applies to the local region. Set both velocities to zero for no additive wind. A nonzero axis and positive radius are required. The three components in precipitation size, fall speed and response refer to rain, snow and hail.

Surface IDs 1 and 3 mark the open and covered test patches. ID 2 encloses the sheltered space below the roof. `weatherDeposit` integrates separate bounded wetness, standing-water and snow-cover fractions on the open patch. Rates are fractions per second. Only the open patch receives deposition in these examples. A project with multiple exposed patches can use the same function with one state object and one sample per patch.

### Receiver history

Initialize a deck through `open.wetness`, `open.standing` and `open.snowCover` in the preset. Each input is a fraction from zero to one. Missing values start dry. The helper samples rain and snow at `open.center`. The independent observation point `data.point` may be under a shelter or outside the storm. A different point costs one extra weather query while the provider is active.

Cover blocks incoming precipitation. Authored drying, runoff and melt continue beneath the roof. Hold any of those rates at zero to retain the corresponding layer. Overlapping receiver boxes keep separate histories. The highest ID supplies the visible mask. Choose a higher ID on the deck than on a shelter that may pass across it if the deck should keep its visible coating.

For another receiver, bind the box once using `setSurface`. Give its coating a separate saved state and a single writer. This example uses a static second receiver called `yard`.

```js
const m=f.extension("atmosphere").methods
const yard={id:5,center:[20,2,0],radii:[4,.35,5],wetness:.18}
if(f.tick===1){
  f.state.yard=weatherSurfaceState(yard)
  m.setSurface("yardStart",{...yard,mask:1+2+8})
}else{
  const local=m.sample({point:yard.center})
  const change=weatherSurfaceStep(yard.id,f.state.yard,local,f.dt,weatherData.rates)
  if(change)m.setSurface("yardUpdate",change)
}
```

`weatherSurfaceStep` updates the supplied state once and returns only changed fields. A paused field or unchanged coating returns `null`. Read the command result on the following tick and handle refusals. A point query observes the previous committed tick. Call `surface({id:5})` to inspect the stored fractions even when a higher-ID receiver covers the point.

## Lightning and thunder

Each strike has a unique integer ID and an issue tick. A future `startTick` is optional. The listener is the camera eye supplied on the issue tick, so the same position reaches both the guest and the cue scheduler. A project can supply a separate listener. The helper matches the confirmed guest ID and start tick, reads the guest's sound ID, and suppresses repeated events. Choose the cue name and numeric code in `audio`. Supply the chosen graph in `play.audio.graphs`.

The default `timing:"tick"` uses the guest’s confirmed `thunderTick`, rounded to the nearest tick from distance and the authored speed. Optional `timing:"sample"` rounds the same delay to the nearest 48 kHz sample. Each tick contains 800 stereo frames. The remainder becomes the cue's `offsetSamples`. Delays below one tick need the strike issued early enough for a confirmed event to be available. A late event plays at the current tick and increments `storm.thunder.late`. The queue holds 16 pending cues and 32 recent IDs. The presets limit a sequence to eight strikes. Pending sounds and recent IDs are ordinary replayed state.

## Verification

Use the SDK environment and the plugin workspace's shared `tools/guestbuild.py`. Run from the Atmosphere package directory.

```sh
python3 -B presets/check.py --author-only
python3 -B presets/check.py --export --report /tmp/weather-proof.json
```

The first command uses blank projects to check storage, validation, track curves, native sound synthesis and the absent-plugin path. The second also installs the local package, runs event and transition fixtures, checks the rendered PCM for silence before the delayed cue and compares the complete WAV after seeking and restoring. It checks event and branch IDs with reduced flashes, compares both audio renders, and verifies every native and sealed player state. `--direct` is an optional CPU-only development check before package assembly. Numerical and audio checks leave presentation quality for the rendered scene review.
