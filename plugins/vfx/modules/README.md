# Typed particle modules

Add a version 1 module to the effect's `modules` array. Reference it from the ordered particle update list with `{"id":"coolNow","type":"custom","module":"cool"}`. The [cook fixture](contract.rs) contains a complete single-emitter system.

```js
({
  id:"cool",version:1,stage:"particleUpdate",
  attributes:{heat:{type:"number",slot:0,initial:1,min:0,max:1}},
  inputs:{
    coolingPerSecond:{param:"rate"},
    palette:{type:"gradient",keys:[[0,[0,0,0,1]],[1,[3,1,.1,1]]]}
  },
  source:`function cool(p,inputs,dt) {
    const heat=max(0,p.heat-inputs.coolingPerSecond*dt)
    return {heat,tint:sampleGradient(inputs.palette,heat)}
  }`,
  writes:["heat","tint"]
})
```

Declare the effect parameter `rate` as a number, for example with default 0.5 and range 0–2. A literal `0.5` also works in place of the binding. Agent calls use `plugin.cook` on the pinned VFX release. `method:"validate"` compiles and reports before `plugin.apply` changes the active configuration. Inspect `report.modules` for exact accesses, field types, table use, packed byte counts, operation cost, instruction source locations and generated shader code.

## Language and state

Use `stage:"particleEvent"` on a [response emitter](../README.md#program-a-response-to-a-particle-event) to read the queued event alongside birth inputs. The generated `bound_` function takes the same fifth argument as `particleSpawn`, plus a sixth `array<vec4f,6>` from `birthSample.eventData`. The first three rows contain xyz position, normal and velocity padded with zero. The fourth is tint. The fifth contains kind, sibling index, requested count and parent ID. The last holds low-24 emission tick and group ordinal followed by two zeroes. For replay use the bound form. The two-argument wrapper supplies zeroes for all six rows.

Use `stage:"particleSpawn"` and a call in `spawn.modules` for a [once-per-birth initializer](../README.md#author-and-inspect-a-birth-program). Its VIR1 program can also read a `vec4` named `p.birthRandom`. For these modules the generated standalone `bound_` function takes a fifth argument, the exact four values in the CPU trace for the same seed, local step and ordinal. The two-argument shader wrapper supplies zeroes. The installed simulation evaluates birth programs on the CPU and the renderer consumes their committed rows.

One function takes `(p,inputs,dt)` and returns an object of typed writes. Local constants reference only earlier definitions. Unsupported calls, cycles, unknown attributes, top-level fields and type errors reject the plan. Error locations use one-based source lines and columns. There are no loops, arbitrary JavaScript calls or imported host functions.

* `dt` and age are seconds. Read `p.id` (birth ordinal in the low 24 bits), `p.age`, `p.normalizedAge`, `p.previous` and writable attributes. Built-in writes support position, velocity, size, rotation, life and linear RGBA tint. Return exactly the declared `writes`.
* Attributes have type `number`, `bool`, `vec2`, `vec3`, `vec4` or `color`. Give each custom attribute an initial value. A vector occupies adjacent scalar slots in a four-lane particle record. Use explicit slots to share layout across modules. Minima and maxima constrain stored values. Read-only declarations use `writable:false`.
* Expressions support scalar and vector arithmetic, swizzles, comparisons, Boolean operators, conditionals, constructors and bounded intrinsic calls. The math set includes min, max, abs, sign, sqrt, saturate, step, smoothstep, mix, clamp, sin, cos, floor, ceil, fract, normalize, length, distance, dot and cross.
* `sampleCurve` and `sampleGradient` use 2–16 sorted keys, linear or step interpolation and clamp, repeat or mirror extrapolation. `sampleTexture` reads RGBA and `sampleField` reads vec3 samples from declared tables. Supply normalized coordinates and x-fastest input values. Filters are linear or nearest. Tables have 1–64 samples per axis and at most 128 cells total.

For a visual function on the live particle pass, use [emitter presentation](../README.md#program-a-visual-change-on-the-gpu). This bounded stage accepts a subset of the same language. Its verified register program is consumed directly as GPU data. The following limits and standalone WGSL export apply to simulation modules.

## Execution and limits

The compiler emits the same VIR1 register program for native authoring and the sandboxed CPU guest. A program reserves 4096 bytes. Its fixed layout takes up to 96 output registers, including constants. Literal tables count toward the byte limit. Each function has at most 8192 UTF-8 bytes, 1024 tokens and 24 nested expressions. An effect supports eight modules, 16 live parameter slots and four custom particle lanes. Register costs estimate work and cannot predict GPU milliseconds.

The main effect path evaluates each update once per simulation step and publishes rows to the renderer. To run the generated shader in an authorized GPU pass, declare `wgslTypes` once, append each `wgsl` and invoke `report.function` with the particle and step length. This wrapper uses defaults and ordinal zero. Supply the ordinal and 16 parameter vectors to the `bound_` form for live inputs. Arbitrary WGSL requires independent GPU pass validation.

## Evidence and reproduction

The [recorded CPU inputs and shader](evidence/cool.json) and [comparison report](evidence/cooling-proof.json) describe an isolated external plugin probe. An invalid shader failed without replacing the active revision. A sealed WebGPU export compared seven 60 Hz checkpoints through tick 180 in both Standard and Compact on Apple Metal. The maximum absolute difference from the CPU reference was 3.73 × 10⁻⁹, below 10⁻⁵. This certifies the tested cooling operation and shader. It makes no bit-identity guarantee for transcendental functions across devices.

From the engine root, run `cargo test --manifest-path plugins/vfx/cook/Cargo.toml --locked contract`. To also check Naga validation and reproduce the public standalone GPU fixture, use the engine's existing development dependencies (Naga 31 with WGSL input and serde_json 1). Set `SDK` to the immutable kit with the public extension fixture and Chromium harness. Choose a fresh output directory.

```sh
d=target/debug/deps
rustc --test --edition 2024 plugins/vfx/modules/tests.rs \
  -L dependency="$d" --extern naga="$(ls -t "$d"/libnaga-*.rlib | head -n1)" \
  --extern serde_json="$(ls -t "$d"/libserde_json-*.rlib | head -n1)" \
  -o target/module-tests
VFX_MODULE_RECORD=target/cool.json target/module-tests
python3 -B plugins/vfx/modules/qualify.py "$SDK" target/cool.json target/cooling
node plugins/vfx/modules/browser.mjs "$SDK" target/cooling
```
