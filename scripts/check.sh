#!/bin/sh
# Unified tiered test, verification, and lint gate for Pure-Venom PsychoEngine.
#
# Usage:
#   ./scripts/check.sh              # Tier 1: fast Venom check, lint, release tests, privacy (default)
#   ./scripts/check.sh --fast       # Tier 1: venom check --all-errors, venom lint + perf guards, venom test --release, privacy
#   ./scripts/check.sh --dev        # Fast local dev loop: venom check + venom test --dev (MAP_JIT, add --vm for pure VM lane)
#   ./scripts/check.sh --quick      # Alias for --dev
#   ./scripts/check.sh --perf-guards # Static perf & structural CI guards (lint ratchets, Box copy trap, plugin copy, shared plugin states, folders of tests)
#   ./scripts/check.sh --verify     # Tier 2: pe-verify (4,560+ PBT, 5,378 BFS, 8 mutants) + pe-examples + pe-kits
#   ./scripts/check.sh --faults     # Mutation-testing guard: verify all 8/8 fail-first verify.breaks gates
#   ./scripts/check.sh --strict-lint # Full Venom lint gate across {packages,plugins,ffi,targets}
#   ./scripts/check.sh --headless   # --fast + --verify + build.sh + native.sh + live CLI/MCP/desktop/Wasm 27/27 parity
#   ./scripts/check.sh --gpu        # Tier 3: hardware WebGPU / Playwright browser checks
#   ./scripts/check.sh --tasks      # Hidden-test benchmark proof
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec "$ROOT/scripts/with-env" "$0" "$@"
fi

mode="${1:---fast}"
mkdir -p "$ROOT/target/test-state"
export ENGINE_STATE="${ENGINE_STATE:-$ROOT/target/test-state}"
export BLOOD_TEST_COHORT="${BLOOD_TEST_COHORT:-1}"

# Per-entry slot selection under external 0700 BLOOD_CACHE_DIR (honoring explicit VENOM_DB).
store_flag() {
  slot="$1"
  if [ -n "${VENOM_DB:-}" ]; then
    mkdir -p "$VENOM_DB"
    printf '%s\n' "--db" "$VENOM_DB"
  else
    printf '%s\n' "--slot" "$slot"
  fi
}

run_venom_slot() {
  slot="$1"
  shift
  if [ -n "${VENOM_DB:-}" ]; then
    mkdir -p "$VENOM_DB"
    (cd "$ROOT" && "$VENOM_BIN" "$@" --db "$VENOM_DB")
  else
    (cd "$ROOT" && "$VENOM_BIN" "$@" --slot "$slot")
  fi
}

run_venom_lint_ro() {
  slot="$1"
  shift
  if [ -n "${VENOM_DB:-}" ]; then
    mkdir -p "$VENOM_DB"
    if (cd "$ROOT" && "$VENOM_BIN" lint --read-only-store --db "$VENOM_DB" "$@"); then
      return 0
    fi
    rc=$?
    [ "$rc" -eq 2 ] || return "$rc"
    (cd "$ROOT" && "$VENOM_BIN" lint --db "$VENOM_DB" "$@")
  else
    if (cd "$ROOT" && "$VENOM_BIN" lint --read-only-store --slot "$slot" "$@"); then
      return 0
    fi
    rc=$?
    [ "$rc" -eq 2 ] || return "$rc"
    (cd "$ROOT" && "$VENOM_BIN" lint --slot "$slot" "$@")
  fi
}

require_venom() {
  if [ ! -x "$VENOM_BIN" ]; then
    echo "error: Venom compiler not found at VENOM_BIN=$VENOM_BIN" >&2
    exit 1
  fi
  if [ ! -d "$BLOOD_STD_STORE" ]; then
    echo "error: Venom std-store not found at BLOOD_STD_STORE=$BLOOD_STD_STORE" >&2
    exit 1
  fi
}

run_dev() {
  require_venom
  shift || true
  use_vm=0
  extra_targets=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --vm) use_vm=1 ;;
      *) extra_targets="$extra_targets $1" ;;
    esac
    shift
  done
  "$ROOT/scripts/wgpu.sh"
  echo "==> [dev] venom check --all-errors (--slot test)"
  run_venom_slot test check --all-errors packages/ plugins/ ffi/ targets/
  if [ "$use_vm" -eq 1 ]; then
    export BLOOD_TEST_VM=1
    echo "==> [dev] venom test --dev (BLOOD_TEST_VM=1, BLOOD_TEST_COHORT=$BLOOD_TEST_COHORT)"
  else
    echo "==> [dev] venom test --dev (BLOOD_TEST_COHORT=$BLOOD_TEST_COHORT)"
  fi
  if [ -n "$extra_targets" ]; then
    # shellcheck disable=SC2086
    run_venom_slot test test --dev --timeout=300 $extra_targets
  else
    run_venom_slot test test --dev --timeout=300 \
      --timeout="pe.every recipe gives the document that it always gave=400" \
      packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/author-worker
  fi
}

run_fast() {
  require_venom
  name=$(sed -n 's/^name=//p' "$ROOT/scripts/venom.pin")
  grep -q "VENOM_TOOLCHAIN: str = \"$name\"" "$ROOT/packages/pe-script/src/compile.blood" || {
    echo "error: scripts/venom.pin and VENOM_TOOLCHAIN in packages/pe-script name different versions" >&2
    exit 1
  }
  "$ROOT/scripts/wgpu.sh"
  echo "==> [fast] venom check --all-errors (packages, plugins, ffi, targets)"
  run_venom_slot test check --all-errors packages/ plugins/ ffi/ targets/

  echo "==> [fast] venom lint correctness & static perf/structural guards (single read-only workspace lint pass)"
  run_venom_lint_ro test targets/ packages/pe-verify packages/pe-examples packages/pe-kits
  lint_json=$(mktemp "$ROOT/target/check-lint-XXXXXX.json")
  trap 'rm -f "$lint_json"' EXIT INT TERM
  # `venom lint --format=json` exits 1 when workspace advisories/warnings exist; capture JSON for ratchet check.
  run_venom_lint_ro test --format=json packages/ plugins/ ffi/ targets/ > "$lint_json" || true
  python3 -B "$ROOT/scripts/check-perf-guards.py" --root "$ROOT" --lint-json "$lint_json"
  rm -f "$lint_json"
  trap - EXIT INT TERM

  # The check and the tests also read the files of tests, so only this finds a program that needs one.
  # Pass --fp-strict --lto off with per-entry slots and preserved outputs to share host obj cache cleanly.
  echo "==> [fast] venom build --release --fp-strict --lto off (pe, player-desktop, author-worker)"
  run_venom_slot pe build pe.main --release --fp-strict --lto off -o "$ROOT/target/check-pe"
  run_venom_slot player build pe_player_desktop.main --release --fp-strict --lto off -o "$ROOT/target/check-player"
  run_venom_slot authoring build pe_player_authoring.main --release --fp-strict --lto off -o "$ROOT/target/check-author-worker"
  rm -f "$ROOT/target/check-pe.publish.lock" "$ROOT/target/check-player.publish.lock" "$ROOT/target/check-author-worker.publish.lock"

  echo "==> [fast] library of recipes in the program"
  python3 -B "$ROOT/scripts/recipe_texts.py" --check
  python3 -B "$ROOT/scripts/project_texts.py" --check

  echo "==> [fast] venom test --release (packages, plugins, ffi, targets/pe, targets/player-desktop, targets/author-worker)"
  # A test that waits for its turn on the graphics card needs more than the usual 30 seconds. The one that is named
  # compiles 17 recipes one after another when the cache of scripts is empty.
  run_venom_slot test test --release --timeout=300 \
    --timeout="pe.every recipe gives the document that it always gave=400" \
    packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/author-worker

  echo "==> [fast] privacy check (staged tree)"
  python3 -B "$ROOT/scripts/check-privacy.py" --staged
}

run_verify() {
  require_venom
  echo "==> [verify] venom test --release packages/pe-verify packages/pe-examples packages/pe-kits"
  run_venom_slot test test --release packages/pe-verify packages/pe-examples packages/pe-kits
}

run_strict_lint() {
  require_venom
  echo "==> [strict-lint] venom lint across all {packages,plugins,ffi,targets}"
  run_venom_lint_ro test packages/ plugins/ ffi/ targets/
}

run_perf_guards() {
  require_venom
  echo "==> [perf-guards] static perf & structural CI guards"
  shift || true
  need_json=1
  for arg in "$@"; do
    case "$arg" in
      --lint-json|--lint-json=*|--skip-lint|--self-test) need_json=0 ;;
    esac
  done
  if [ "$need_json" -eq 1 ]; then
    lint_json=$(mktemp "$ROOT/target/perf-lint-XXXXXX.json")
    trap 'rm -f "$lint_json"' EXIT INT TERM
    run_venom_lint_ro test --format=json packages/ plugins/ ffi/ targets/ > "$lint_json" || true
    python3 -B "$ROOT/scripts/check-perf-guards.py" --root "$ROOT" --lint-json "$lint_json" "$@"
    rm -f "$lint_json"
    trap - EXIT INT TERM
  else
    python3 -B "$ROOT/scripts/check-perf-guards.py" --root "$ROOT" --venom-bin "$VENOM_BIN" "$@"
  fi
}

run_faults() {
  require_venom
  echo "==> [faults] Venom pe-verify 8/8 fail-first verify.breaks mutation guard"
  shift_flag="${2:-}"
  if [ "$shift_flag" = "--no-gpu" ]; then
    python3 -B "$ROOT/scripts/check-faults.py" --no-gpu
  else
    python3 -B "$ROOT/scripts/check-faults.py"
  fi
}

run_wasm_parity() {
  parity_dir=$(mktemp -d "$ROOT/target/headless-parity-XXXXXX")
  trap 'rm -rf "$parity_dir"' EXIT INT TERM

  echo "==> [headless] live player-desktop --headless --self-test & --preview-worker"
  "$ROOT/target/native/psychoengine-player" --headless --self-test
  "$ROOT/target/native/psychoengine-player" --preview-worker "$parity_dir" --self-test

  echo "==> [headless] live Node 24 verification of target/client/player_bg.wasm (0 imports, 27/27 parity)"
  node --input-type=module - "$ROOT/target/client/player_bg.wasm" "$parity_dir/preview_report.json" "$ROOT/targets/player-web/runtime_adapter.mjs" <<'EOF'
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { pathToFileURL } from 'node:url';

const [wasmPath, nativeJsonPath, adapterPath] = process.argv.slice(2);
const adapter = await import(pathToFileURL(adapterPath).href);

const rawBytes = fs.readFileSync(wasmPath);
const mod = new WebAssembly.Module(rawBytes);
const imports = WebAssembly.Module.imports(mod);
const nameSections = WebAssembly.Module.customSections(mod, 'name');
assert.equal(imports.length, 0, `Expected 0 host imports, got ${imports.length}`);
assert.equal(nameSections.length, 0, `Expected 0 name sections, got ${nameSections.length}`);

const wasm = adapter.initSync({ module: mod });
const goldenMath = adapter.verifyGoldenMath();
assert.equal(goldenMath.ok, true);
assert.equal(goldenMath.blake3, 'c75b29f38e4090c020c0b0a3a5bb7c102c9574b37fe1634621d75f51ed9f4800');

const nativeReport = JSON.parse(fs.readFileSync(nativeJsonPath, 'utf8'));
const artSlice = adapter.runArtSlice();
const ifaceSlice = adapter.runInterfaceSlice();
const boxesHex = adapter.runPhysicsBoxes16x60();
const buoy = adapter.runOceanBuoyancySlice();
const echoRes = adapter.runEchoSwitchesRoute();
const sim15 = adapter.runSim15PluginsSlice();
const fullRen = adapter.runFullPipelineSlice(320, 180);

function makeMockGpu() {
  const counts = { draws: 0, dispatches: 0 };
  const pass = () => ({
    setPipeline() {}, setBindGroup() {}, setVertexBuffer() {}, setIndexBuffer() {},
    setViewport() {}, setScissorRect() {},
    draw() { counts.draws++; }, drawIndexed() { counts.draws++; },
    drawIndirect() { counts.draws++; }, drawIndexedIndirect() { counts.draws++; },
    dispatchWorkgroups() { counts.dispatches++; }, end() {},
  });
  const device = {
    createBuffer(d) { return { d, destroy() {}, async mapAsync() {}, getMappedRange(o, s) { return new ArrayBuffer(s || 0); }, unmap() {} }; },
    createTexture(d) { return { d, createView() { return {}; }, destroy() {} }; },
    createSampler() { return {}; }, createShaderModule() { return {}; },
    createBindGroupLayout() { return {}; }, createPipelineLayout() { return {}; },
    createBindGroup() { return {}; },
    createRenderPipeline() { return { getBindGroupLayout() { return {}; } }; },
    createComputePipeline() { return { getBindGroupLayout() { return {}; } }; },
    createQuerySet() { return { destroy() {} }; },
    createCommandEncoder() {
      return {
        beginRenderPass: pass, beginComputePass: pass,
        copyBufferToBuffer() {}, copyTextureToBuffer() {}, copyTextureToTexture() {},
        clearBuffer() {}, resolveQuerySet() {}, finish() { return {}; },
      };
    },
    pushErrorScope() {}, async popErrorScope() { return null; },
    queue: { writeBuffer() {}, writeTexture() {}, submit() {} },
  };
  const canvas = {
    width: 320, height: 180,
    getContext() { return { configure() {}, getCurrentTexture() { return { createView() { return {}; } }; } }; },
  };
  return { device, canvas, counts };
}

const g36 = makeMockGpu();
const ren36 = await adapter.Renderer.connect(g36.canvas, 320, 180, { device: g36.device });
assert.equal(ren36.drawAll36Demo().seenOpcodes, 36);
ren36.free();

const g2 = makeMockGpu();
const ren2 = await adapter.Renderer.connect(g2.canvas, 320, 180, { device: g2.device });
let f3Header = null, f3Draws = 0, f3Dispatches = 0;
for (let f = 0; f < 3; f++) {
  const db = g2.counts.draws, dpb = g2.counts.dispatches;
  const r = ren2.draw(1 / 60);
  if (f === 2) { f3Header = r.header; f3Draws = g2.counts.draws - db; f3Dispatches = g2.counts.dispatches - dpb; }
}
const multiStreamB3 = ren2.cmdStreamBlake3();
const rbHex = adapter.runReadbackDigest(320, 180, 3);

// 27/27 Bit-Exact Native player-desktop == Wasm32 player-web parity assertions:
const checks = [
  ['art.shapesBlake3', artSlice.shapesBlake3, nativeReport.artShapesBlake3],
  ['art.mlb1Bc7Blake3', artSlice.mlb1Bc7Blake3, nativeReport.artMlb1Bc7Blake3],
  ['interface.quadCount', ifaceSlice.quadCount, nativeReport.interfaceQuads],
  ['interface.patchCount', ifaceSlice.patchCount, nativeReport.interfacePatches],
  ['interface.drawListBlake3', ifaceSlice.drawListBlake3, nativeReport.interfaceDrawListBlake3],
  ['world.boxes16x60', boxesHex, nativeReport.boxes16x60],
  ['ocean.coupledBuoyancyHex', buoy.coupledPhysicsHex, nativeReport.coupledBuoyancyHex],
  ['ocean.snapshotBlake3', buoy.oceanSnapshotBlake3, nativeReport.oceanSnapshotBlake3],
  ['echo.switchesHex', echoRes.digestHex, nativeReport.echoSwitchesHex],
  ['sim15.pluginCount', sim15.pluginCount, nativeReport.sim15PluginCount],
  ['sim15.servicesVerified', sim15.servicesVerified, nativeReport.sim15ServicesVerified],
  ['sim15.topoOrder', sim15.topoOrder, nativeReport.sim15TopoOrder],
  ['sim15.aggregateBlake3', sim15.aggregateBlake3, nativeReport.sim15AggregateBlake3],
  ['audio.pcmBlake3', sim15.audioPcmBlake3, nativeReport.audioPcmBlake3],
  ['fullRender.cmdCount', fullRen.cmdCount, nativeReport.fullRenderCmdCount],
  ['fullRender.drawCalls', fullRen.drawCalls, nativeReport.fullRenderDraws],
  ['fullRender.computeDispatches', fullRen.computeDispatches, nativeReport.fullRenderDispatches],
  ['fullRender.frameUniformBlake3', fullRen.frameUniformBlake3, nativeReport.fullRenderFrameUniformBlake3],
  ['fullRender.clusterBlake3', fullRen.clusterBlake3, nativeReport.fullRenderClusterBlake3],
  ['fullRender.cullBlake3', fullRen.cullBlake3, nativeReport.fullRenderCullBlake3],
  ['fullRender.cmdStreamBlake3', fullRen.cmdStreamBlake3, nativeReport.fullRenderCmdStreamBlake3],
  ['fullRender.readbackBlake3', fullRen.readbackBlake3, nativeReport.fullRenderReadbackBlake3],
  ['multiRender.cmdCount', f3Header.cmdCount, nativeReport.cmds],
  ['multiRender.drawCalls', f3Draws, nativeReport.draws],
  ['multiRender.computeDispatches', f3Dispatches, nativeReport.dispatches],
  ['multiRender.cmdStreamBlake3', multiStreamB3, nativeReport.multiCmdStreamBlake3],
  ['readback.blake3', rbHex, nativeReport.readbackBlake3],
];
for (const [label, got, want] of checks) {
  assert.equal(got, want, `Native == Wasm32 mismatch on ${label}`);
}

for (let w = 0; w < 5; w++) ren2.draw(1 / 60);
const memBefore = wasm.memory.buffer.byteLength;
for (let i = 0; i < 60; i++) ren2.draw(1 / 60);
assert.equal(wasm.memory.buffer.byteLength - memBefore, 0, 'Linear memory grew during steady frames');
ren2.free();
console.log(`PASS: Wasm32 verified (0 imports, 0 name sections, 36/36 opcodes, ${checks.length}/${checks.length} bit-exact parity, 0 B growth)`);
EOF

  rm -rf "$parity_dir"
  trap - EXIT INT TERM
}

run_headless() {
  run_fast
  run_verify

  echo "==> [headless] build Venom CLI + Wasm32 player"
  "$ROOT/scripts/build.sh"

  echo "==> [headless] build Venom native desktop player"
  "$ROOT/scripts/native.sh"

  echo "==> [headless] live ./pe plugins list, ./pe verify --echo, ./pe mcp --self-test"
  "$ROOT/pe" plugins list >/dev/null
  "$ROOT/pe" verify --echo
  "$ROOT/pe" mcp --self-test

  run_wasm_parity
}

run_gpu() {
  echo "==> [gpu] daemon socket CLI + MCP + browser acceptance"
  python3 -B "$ROOT/tests/e2e/agent.py" --socket --browser

  echo "==> [gpu] live play/edit Playwright + WebGPU test"
  node --test "$ROOT/tests/e2e/live-play-edit.test.mjs"

  echo "==> [gpu] SDK browser acceptance"
  sdk_dir=$(mktemp -d "$ROOT/target/sdk-gpu-XXXXXX")
  trap 'rm -rf "$sdk_dir"' EXIT INT TERM
  python3 -B "$ROOT/tests/e2e/sdk.py" --folder "$sdk_dir"
  rm -rf "$sdk_dir"
  trap - EXIT INT TERM

  if [ -d "$ROOT/target/play" ]; then
    echo "==> [gpu] browser smoke test"
    node "$ROOT/tests/plugins/browser.mjs"
  fi
}

run_tasks() {
  echo "==> [tasks] hidden-test benchmark proof"
  python3 -B "$ROOT/scripts/tasks.py" prove all
}

case "$mode" in
  --fast) run_fast ;;
  --dev|--quick) run_dev "$@" ;;
  --perf-guards) run_perf_guards "$@" ;;
  --verify) run_verify ;;
  --faults) run_faults "$@" ;;
  --tasks) run_tasks ;;
  --headless) run_headless ;;
  --gpu) run_gpu ;;
  --strict-lint) run_strict_lint ;;
  -h|--help)
    sed -n '2,15p' "$0"
    ;;
  *)
    echo "Unknown mode: $mode (use --fast, --dev, --quick, --perf-guards, --verify, --faults, --tasks, --headless, --gpu, or --strict-lint)" >&2
    exit 2
    ;;
esac
