# Reproduce the VFX material checks

The [SDK 220 measurements](../../../../docs/evidence/sdk220/vfx.json) compare VFX 0.10.0 and 0.11.0 on the same player. The [SDK 221 upgrade checks](../../../../docs/evidence/sdk221/vfx-recook.json) use both sets of input digests as independent controls.

Use a source checkout with the VFX tests, Python 3.10 or newer, Node, Playwright and pngjs, and a WebGPU-enabled Chromium. Use a fresh output directory for every run. These are local development fixtures with synthetic scenes. Session data, recordings and temporary exports under the output directory are private.

Set `SDK220` and `SDK221` to the absolute paths of the two verified SDKs. Set `CHROMIUM` to the browser executable and `NODE_LIB` to the absolute directory that contains the installed Playwright and pngjs packages. Set `OLD` and `NEW` to the respective package directories containing `plugin.json`. Both pins and the 18 grants are checked by the upgrade fixtures.

| VFX | Package digest |
| --- | --- |
| 0.10.0 | `d15f395619605b6d44d7adfe9ef37a1da38a08ae87cac44e767d782d93bc8932` |
| 0.11.0 | `16265deef9f356ddd48913ca1c0162e22cc4159998feb4f8bc8ae0e39613fa16` |

## Author and export the controls

Run the following blocks in order, from the checkout root in the same shell. They use SDK 220 first. The native projects require the VFX input. One pair has an independent presentation override. In both pairs the first build omits the material policy and the second allows material ID 2.

```sh
set -eu
D="$PWD/plugins/vfx/tests"
M="$D/materials"
OUT="$(mktemp -d)"
printf 'Results in %s\n' "$OUT"
export CHROMIUM NODE_LIB DEFAULT_GPU=1 PYTHONDONTWRITEBYTECODE=1
unset ENGINE_SOCKET VFX_STUDIO
export VFX_SDK="$SDK220" ENGINE_HOME="$SDK220" ENGINE="$SDK220/bin/pe"
export ENGINE_STATE="$OUT/state220"
export VFX_SDK_SHA256=4feedc4f46ea14b7bda79f38c1ec6e1df0447aca869bb65d97447c50f9f4b049
export PYTHONPATH="$VFX_SDK/scripts:$VFX_SDK/tests"

python3 -B "$D/input_surfaces.py" "$OLD" "$OUT/pair/previous" prepare
python3 -B "$D/input_surfaces.py" "$NEW" "$OUT/pair/candidate" prepare
python3 -B "$D/input_surfaces.py" "$OLD" "$OUT/auxiliary/previous" prepare --auxiliary
python3 -B "$D/input_surfaces.py" "$NEW" "$OUT/auxiliary/candidate" prepare --auxiliary
python3 -B "$D/input_surfaces.py" "$NEW" "$OUT/pair/candidate" replay
python3 -B "$D/input_surfaces.py" "$NEW" "$OUT/auxiliary/candidate" replay --auxiliary
python3 -B "$D/discovery.py" "$NEW" "$OUT/discovery"
python3 -B "$M/shared.py" "$D" "$NEW" "$OUT/shared" "$ENGINE"
python3 -B "$M/private-upgrade.py" "$OLD" "$NEW" "$OUT/privatePlain"
python3 -B "$M/private-upgrade.py" "$OLD" "$NEW" "$OUT/privateLooks" --auxiliary

python3 -B "$D/decals.py" prepare "$NEW" "$OUT/legacy"
python3 -B "$D/decals.py" controls "$NEW" "$OUT/controls" --baseline "$OLD"
python3 -B "$D/decals.py" pressure "$NEW" "$OUT/controls" --baseline "$OLD"
cp "$OUT/controls/controls.json" "$OUT/legacy/controls.json"
```

The SDK 220 upgrade driver makes changes on private branches of its own synthetic projects. Each branch restores the required input and passes the package tests before promotion. The original running revision continues to ticks 15 and 32.

## Compare the images, coverage and live edits

Run each browser command serially. The fixed-input case should omit the 4-byte material image per pixel only when `surfaces` is missing and no other reader needs it. The independent `inspector` compute pass reads IDs 193 and 2. The live test enables the policy, checks it through an attached instance and rolls it back without changing the graph.

```sh
for P in standard compact
do
  for S in "$OUT/pair" "$OUT/auxiliary"
  do
    node "$D/input_surfaces.mjs" "$S/previous" "$S/candidate" "$S/comparison" "$P"
  done
  S="$OUT/pair"
  node "$D/input_surfaces.mjs" "$S/previous" "$S/candidate" "$S/comparison" "$P" --conservative
  node "$M/shared.mjs" "$OUT/shared" "$P"
  node "$M/standalone.mjs" "$S" "$P"
  node "$M/launch.mjs" "$S" "$P"
  python3 -B "$D/input_surfaces.py" "$NEW" "$S/candidate" "$P"
  python3 -B "$D/input_surfaces.py" "$NEW" "$S/candidate" "meters-$P"
  node "$D/decals.mjs" "$OUT/legacy" "$P" --controls --all-restores
done
python3 -B "$D/decals.py" verify "$NEW" "$OUT/legacy"
```

The browser pairs compare ticks 3 and 15 before and after restoration. The worker test controls the shipped worker directly. The launch test opens each exported game's entry page and starts play with Enter. Coverage in the paired 640 × 360 captures is kept separate from single-emitter measurements at 320 × 180.

## Measure a fixed frame

The timing test benefits from an idle GPU with timestamp queries. The results include both filter states and both package versions. Inspect the count of returned timestamps before interpreting differences. The byte counts are renderer estimates. Short differences on shared hardware are insufficient to demonstrate a gameplay speedup.

```sh
for P in standard compact
do
  node "$M/cost.mjs" "$OUT/pair" "$P" first 1280x720
  python3 -B "$M/read_cost.py" "$OUT/pair/timings/first-$P"
done
```

## Upgrade atomically on SDK 221

Keep the previous control exports. Each command below creates fresh projects with required inputs. The driver previews the exact recook, verifies rejection of an incorrect compiled digest, commits and retries the update, then repeats the procedure on rollback. Previous runs remain open for comparison against the new head. This section needs only the native CLI.

```sh
export VFX_SDK="$SDK221" ENGINE_HOME="$SDK221" ENGINE="$SDK221/bin/pe"
export ENGINE_STATE="$OUT/state221"
export VFX_SDK_SHA256=f962290739bb4f3fd670ea6a7d94e8fbf3a0dcdd445a67ea612116122100c6d9
export PYTHONPATH="$VFX_SDK/scripts:$VFX_SDK/tests"
python3 -B "$M/recook.py" "$OLD" "$NEW" "$OUT" "$OUT/atomicPlain"
python3 -B "$M/recook.py" "$OLD" "$NEW" "$OUT" "$OUT/atomicLooks" --auxiliary
```
