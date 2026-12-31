# Light profiles

A spot light can take its distribution from a photometric file or project an image. Import an IESNA LM-63 `.ies` file, or a PNG or JPEG gobo, as a `profile` asset. Then name it in the light's `profile`:

```sh
pe --session "$SID" asset.import --base "$REV" --id batwing --path assets/source/batwing.ies \
  --author "Studio" --license "CC0-1.0" --distribute true --settings '{"kind":"profile"}' --key batwing
pe --session "$SID" scene.patch --base "$REV" --key downlight --ops '[
  {"op":"create","id":"downlight","at":[0,4.5,0],"components":{"Light":{
    "shadow":"map","color":"#ffffff","lumens":1826,"radius":12,
    "spot":{"direction":[0,-1,0],"inner":66,"outer":75},
    "profile":{"asset":"batwing","roll":30}}}}]'
```

`REV` is the `revision` of `session.attach`, and later the `revision` that the edit before returned.

The [complete project](../tests/fixtures/light-profile.venom) places an asymmetric batwing twice and a gobo once. Its assets are in `tests/fixtures/light-profile.assets`.

## The frame

A profile turns with its light. The beam is the spot's `direction` in the entity's frame. The profile's first axis is the entity's local X, projected across the beam and turned `roll` degrees towards its second axis. The second axis is the first crossed with the beam. For a downlight whose local X points east, the second axis points north, and a positive roll turns the profile counterclockwise seen from above.

| Mapping | First axis | Second axis |
| --- | --- | --- |
| Photometric (`.ies`) | C0, horizontal angle 0° | C90 |
| Projected (image) | towards the image's right | towards the image's top |

## Photometric profiles

The importer reads type C photometry (`1` in the photometric type field) with `TILT=NONE` or `TILT=INCLUDE`. An included tilt table is skipped. It accepts every symmetry LM-63 allows: horizontal angles of 0 alone, 0–90, 0–180, 0–360 and 90–270, with up to 1,024 angles on each axis. Types A and B, a `TILT=` file reference, angles out of order and a file that sends no light are refused with an error that names the fault.

The asset holds a 128 × 128 map of relative intensity, horizontal angle across and angle from the beam down, at 1.4° a texel in each direction. Each texel is the file's intensity at its centre, read between the file's angles, normalised to its peak and stored in 8-bit sRGB. Above a tenth of the peak, a texel holds the file's value to within 1.5 percent.

The light's `lumens` stays its total flux. The profile only reshapes where that flux goes. A plain spot spreads its lumens evenly over its cone. A photometric profile instead multiplies the light by 4π over the profile's solid angle at peak one: 6.89 for the fixture's batwing. Its peak then carries what a point source of the same flux would send if it sent everything at that intensity. The multiplier is capped at 256, as a narrow spot is. `asset.import` reports `lumens` and `peakCandela` from the file, so set the light's `lumens` to the reported value to reproduce the file's absolute candela.

The spot's cone still applies on top of the profile, fading from `inner` to `outer`. Set `outer` past the widest angle at which the file sends light, or the cone clips it.

## Projected profiles

A PNG or JPEG of any size is averaged in linear light into a 128 × 128 square, kept in one channel when it is grey and in three otherwise. The image fills the square around the spot's cone: its edges reach `outer` along the frame's axes, and only the circle inside the cone is lit. It multiplies the plain spot. A white texel passes the light unchanged, black stops it, and a colour tints it. The light keeps its cone normalisation, so the image never makes the light brighter than its plain spot.

## Where the profile applies

Every native path to a lamp's light goes through one function, `source_power` in `sources.wgsl`, so the same profile applies to:

- surfaces under a mapped light, under proxy visibility and with `shadow: "none"`;
- indirect probe updates and traced hits;
- in-scattering in the participating medium.

Plugins that read lights through `oe_source_power` see the plain cone (see Limits).

## Storage and cost

The profiles that a project's lights name, up to 256 sorted by asset ID, become layers of one sRGB texture array, which the shaders sample through four texel loads. The array takes binding 45 and needs no sampler. A project without profiles binds one dark texel. Each layer's multiplier is stored in the lamp tables at binding 46, the uniform that also holds the area highlight table.

| Profile | Texels a side | Memory per profile | Most memory |
| --- | --- | --- | --- |
| Standard | 128 | 64 KiB | 16 MiB at 256 profiles |
| Compact and mobile | 64 | 16 KiB | 4 MiB |

Each lit pixel pays this for each profiled spot that reaches it: one frame built from the beam, an `atan2` and an `acos` (or a divide for a projected profile), four texel loads and a bilinear blend. In the fixture, three profiled spots cover most of a 960 × 540 view. On an Apple M3 Max the forward pass took 1.97 ms with profiles and 1.99 ms without in the standard profile, and 1.29 ms against 1.34 ms in the compact one. The difference is inside the GPU clock's noise.

A build carries each profile's map in `world.json`: about 22 KB for a grey profile and 66 KB for a coloured image. It keeps every profile that a scene light names, or a light in a prefab that a streamed world stamps while it runs. A streamed region's lamps then find their layers as any other light does.

## Switch it off for one draw

`shading: {lightProfiles: false}` draws every spot with its plain cone and its plain cone normalisation, exactly as without a profile. `renderer.report().shading.lightProfiles` says whether profiles were on. `renderer.report().localShadows.profiles` lists each layer's asset, mapping, channels and multiplier, with the texels a side, the bytes and the capacity.

## Verification

```bash
./scripts/with-env venom test --release packages/render/src/profile_needs_tests.blood
./scripts/with-env venom test --release packages/render/src/lamp_light_tests.blood
python3 scripts/author.py tests/fixtures/light-profile.venom --out target/light-profile --browser
node tests/e2e/light-profile.mjs target/light-profile
```

The Venom tests cover:

- **Parsing:** the reader unfolds a quadrant-symmetric file and skips an included tilt table.
- **Rasters:** every texel of the photometric map matches the file at its centre, and the stored solid angle and flux match the file's. A projected image averages into its square.
- **Limits:** when a scene names too many profiles, those of the brightest lamps stay.

The browser fixture reads the floor under each spot with profiles on and off. The ratio of the two cancels distance, cosine, cone and floor, and leaves the profile's value towards that point. Divided by the ratio straight below, it must follow the `.ies` file, which the fixture reads itself, at 73 points out to 60° from the beam. It must hold within 5 percent (8 percent in the compact profile) wherever the file sends at least a quarter of its on-axis intensity. Measured, in standard and compact:

| Spot | Worst error | Mean error | Gain straight below, against the file's |
| --- | --- | --- | --- |
| Batwing through a shadow map | 1.8%, 3.6% | 0.7%, 1.4% | 0.820, 0.825 against 0.815 |
| Batwing unshadowed, turned 30° | 2.6%, 4.4% | 0.6%, 1.4% | 0.818, 0.824 against 0.815 |

With proxy visibility the mapped spot's floor changes by 0 percent. On the gobo, white pixels pass the plain spot within 3 percent and black ones stop it. The mid-grey square passes 0.2159 against sRGB 128's linear 0.2158. Each lands where the image puts it, neither mirrored nor turned.

## Limits

- Only spot lights take a profile. Point lights, and type C files meant for a full sphere, are not supported.
- Plugins that read lights through `oe_source_power` see the plain cone and the plain cone normalisation.
- Lights that a camera override, a plugin light stream or a film light replace have no profile.
- The cone clips the profile, and the multiplier stops at 256, about a profile narrower than 0.05 sr.
- The map resolves 1.4° (2.8° in the compact and mobile profiles). A file with finer detail, such as a cut-off a degree wide, is smoothed.
- The photometric map is grey. Colour comes only from a projected image.
- A project shows at most 256 profiles at once. The lights of any beyond the first 256 by asset ID shine with their plain cone.
- A profile is project data. Gameplay cannot change or read it, and it stays out of driven state hashes.
