#!/bin/sh
# Unified tiered test, verification, and lint gate for Pure-Venom PsychoEngine.
#
# Usage:
#   ./scripts/check.sh              # Tier 1: fast Venom check, lint, release tests, privacy (default)
#   ./scripts/check.sh --fast       # Tier 1: venom check --all-errors, lint + perf guards, release tests (skips @tag("soak")/gpu-bench; PE_INCLUDE_SOAKS=1 for all), privacy
#   ./scripts/check.sh --changed [ref] [--dev] [--vm] [--all-tags] [--dry-run] # Fast git-diff gate: check + lint + venom test --all-reaching on affected targets only
#   ./scripts/check.sh --dev        # Fast local dev loop: venom check + venom test --dev (LLVM+libLLVM on macOS, add --vm for pure VM lane; skips soak/gpu-bench unless targets given)
#   ./scripts/check.sh --quick      # Alias for --dev
#   ./scripts/check.sh --perf-guards # Static perf & structural CI guards (lint ratchets, Box copy trap, plugin copy, shared plugin states, folders of tests)
#   ./scripts/check.sh --verify     # Tier 2: pe-verify (4,560+ PBT, 5,378 BFS, 8 mutants) + pe-examples + pe-kits + all @tag("soak") tests
#   ./scripts/check.sh --faults     # Mutation-testing guard: verify all 8/8 fail-first verify.breaks gates
#   ./scripts/check.sh --strict-lint # Full Venom lint gate across {packages,plugins,ffi,targets}
#   ./scripts/check.sh --headless   # --fast + @tag("soak") + build.sh + native.sh + live CLI/MCP/desktop/Wasm 27/27 parity
#   ./scripts/check.sh --gpu        # Tier 3: @tag("gpu-bench") + hardware WebGPU / Playwright browser checks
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
# Venom v18 supports opt-in release verdict caching for pure tests (overridable via BLOOD_TEST_RELEASE_VERDICTS=0).
export BLOOD_TEST_RELEASE_VERDICTS="${BLOOD_TEST_RELEASE_VERDICTS:-1}"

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

# Brings the test store up to date without checking twice. Venom refuses that when files changed since the last
# load, and then a full load does it.
load_workspace() {
  said=$(mktemp "$ROOT/target/load-XXXXXX")
  if run_venom_slot test load --stage-only . >"$said" 2>&1; then
    cat "$said"
    rm -f "$said"
    return 0
  fi
  if grep -q 'unchecked changes' "$said"; then
    rm -f "$said"
    run_venom_slot test load .
    return $?
  fi
  # After an upgrade of the compiler the store still names the standard library of the old one. A check that names no
  # folder moves it on, a little faster than a whole load.
  if grep -q 'store is pinned to another' "$said"; then
    rm -f "$said"
    run_venom_slot test check --all-errors
    return $?
  fi
  cat "$said" >&2
  rm -f "$said"
  return 1
}

# Fails on every lint error, and on a warning in targets/, pe-verify, pe-examples and pe-kits, from the JSON report $1
# of `venom lint`. With a second argument it names the warnings elsewhere, which older code still has.
# It leaves swallowed errors to check-perf-guards.py, which holds each package to a cap.
strict_lint() {
  python3 -B - "$@" <<'PY'
import json, sys
from pathlib import Path

data = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
strict_prefixes = ("targets/", "packages/pe-verify/", "packages/pe-examples/", "packages/pe-kits/")
capped_rules = ("silent_catch", "empty_catch_swallow")
if "findings" not in data:
    sys.exit(f"error: venom lint gave no report: {data.get('message', '')}")
bad, known = [], []
for f in data.get("findings", []):
    sev = f.get("severity", "")
    if sev not in ("error", "warning") or (sev == "warning" and f.get("rule") in capped_rules):
        continue
    span = f.get("span") or {}
    fp = str(span.get("file", "")).replace("\\", "/")
    row = (fp, span.get("line", 0), sev, f.get("rule", ""), f.get("message", ""))
    (bad if sev == "error" or fp.startswith(strict_prefixes) else known).append(row)
if len(sys.argv) > 2:
    for fp, line, sev, rule, msg in known:
        print(f"{fp}:{line}: {sev} [{rule}]: {msg}")
if bad:
    for fp, line, sev, rule, msg in bad:
        print(f"{fp}:{line}: {sev} [{rule}]: {msg}", file=sys.stderr)
    sys.exit(f"error: {len(bad)} lint error(s), or warning(s) in strict directories ({', '.join(strict_prefixes)})")
PY
}

run_venom_lint_ro() {
  slot="$1"
  shift
  if [ -n "${VENOM_DB:-}" ]; then
    mkdir -p "$VENOM_DB"
    set -- --db "$VENOM_DB" "$@"
  else
    set -- --slot "$slot" "$@"
  fi
  # A store that is missing or older than the files is refused, on stderr or in the JSON of stdout.
  # The second call may write, and brings it up to date.
  said=$(mktemp "$ROOT/target/lint-ro-XXXXXX")
  rc=0
  (cd "$ROOT" && "$VENOM_BIN" lint --read-only-store "$@" >"$said" 2>"$said.err") || rc=$?
  if [ "$rc" -eq 2 ] || { [ "$rc" -ne 0 ] && grep -q -- '--read-only-store' "$said" "$said.err"; }; then
    rm -f "$said" "$said.err"
    (cd "$ROOT" && "$VENOM_BIN" lint "$@")
    return $?
  fi
  cat "$said"
  cat "$said.err" >&2
  rm -f "$said" "$said.err"
  return "$rc"
}

# Builds the players that the tests listed in $1 need, if they are missing or outdated. scripts/player_tests.txt names
# those tests. Without one of them this is a single awk over the list: no Python, no digest and no compiler.
ready_players() {
  needs=$(awk -F '\t' '
    NR == FNR { if ($0 !~ /^#/ && NF == 2) kinds[$2] = kinds[$2] " " $1; next }
    { sub(/ \(depth [0-9]+, [A-Za-z]+\)$/, ""); if ($0 in kinds) want = want kinds[$0] }
    END { if (want ~ /native/) print "native"; if (want ~ /web/) print "web" }
  ' "$ROOT/scripts/player_tests.txt" "$1") || return 1
  [ -n "$needs" ] || return 0
  # shellcheck disable=SC2086
  python3 -B "$ROOT/scripts/ready_players.py" $needs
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
  python3 -B "$ROOT/scripts/native_libraries.py"
  "$ROOT/scripts/wgpu.sh"
  echo "==> [dev] venom load --stage-only + check --all-errors (--slot test)"
  load_workspace
  run_venom_slot test check --all-errors packages/ plugins/ ffi/ targets/
  if [ "$use_vm" -eq 1 ]; then
    export BLOOD_TEST_VM=1
    echo "==> [dev] venom test --dev (BLOOD_TEST_VM=1)"
  else
    # On macOS, default `--dev` tests to LLVM + in-process libLLVM rather than `dev_arm64` MAP_JIT
    # (3-20x faster execution and warm verdict cache hits; respects explicit user overrides).
    if [ "$(uname -s)" = Darwin ]; then
      export BLOOD_DEV_BACKEND="${BLOOD_DEV_BACKEND:-llvm}"
      if [ -n "${BLOOD_LIBLLVM:-}" ] && [ -z "${BLOOD_CC:-}" ]; then
        export BLOOD_TEST_CC="${BLOOD_TEST_CC:-libllvm}"
      fi
    fi
    echo "==> [dev] venom test --dev (BLOOD_DEV_BACKEND=${BLOOD_DEV_BACKEND:-auto} BLOOD_TEST_CC=${BLOOD_TEST_CC:-auto})"
  fi
  if [ -n "$extra_targets" ]; then
    # shellcheck disable=SC2086
    run_venom_slot test test --dev --timeout=300 $extra_targets
  elif [ "${PE_INCLUDE_SOAKS:-0}" = "1" ]; then
    run_venom_slot test test --dev --timeout=300 \
      --timeout="pe.every recipe gives the document that it always gave=400" \
      packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/player-web targets/kernel-yard targets/author-worker
  else
    run_venom_slot test test --dev --timeout=300 \
      --skip-tag soak --skip-tag gpu-bench \
      --timeout="pe.every recipe gives the document that it always gave=400" \
      packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/player-web targets/kernel-yard targets/author-worker
  fi
}

run_changed() {
  shift || true
  base_ref=""
  test_mode="release"
  use_vm=0
  all_tags=0
  dry_run=0
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --dev) test_mode="dev" ;;
      --vm) test_mode="dev"; use_vm=1 ;;
      --release) test_mode="release" ;;
      --all-tags) all_tags=1 ;;
      --dry-run) dry_run=1 ;;
      --base)
        shift || { echo "error: --base requires a git ref" >&2; exit 2; }
        base_ref="$1"
        ;;
      --base=*) base_ref="${1#--base=}" ;;
      -h|--help)
        echo "Usage: ./scripts/check.sh --changed [base-ref] [--dev] [--vm] [--release] [--all-tags] [--dry-run]"
        echo "  Resolves changed files relative to base-ref (default: origin/main -> main -> HEAD) plus working tree,"
        echo "  runs venom check, venom lint on modified .blood files, static perf guards, and venom test --all-reaching."
        return 0
        ;;
      -*)
        echo "Unknown --changed option: $1 (use --dev, --vm, --release, --all-tags, --base <ref>, or --dry-run)" >&2
        exit 2
        ;;
      *)
        if [ -n "$base_ref" ]; then
          echo "error: unexpected extra argument to --changed: $1 (base ref already set to $base_ref)" >&2
          exit 2
        fi
        base_ref="$1"
        ;;
    esac
    shift
  done

  changed_dir=$(mktemp -d "$ROOT/target/check-changed-XXXXXX")
  plan_json="$changed_dir/plan.json"
  list_out="$changed_dir/list.txt"
  targets_tmp="$changed_dir/targets.txt"
  lint_tmp="$changed_dir/lint.txt"
  unit_tmp="$changed_dir/unit.txt"
  trap 'rm -rf "$changed_dir"' EXIT INT TERM

  if [ -n "$base_ref" ]; then
    python3 -B "$ROOT/scripts/changed_targets.py" --root "$ROOT" --base "$base_ref" --json > "$plan_json"
  else
    python3 -B "$ROOT/scripts/changed_targets.py" --root "$ROOT" --json > "$plan_json"
  fi

  resolved_base=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field base)
  python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field testTargets > "$targets_tmp"
  python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field lintFiles > "$lint_tmp"
  python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field unitTests > "$unit_tmp"
  changed_count=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field changedFiles | wc -l | tr -d ' ')
  target_count=$(wc -l < "$targets_tmp" | tr -d ' ')
  lint_count=$(wc -l < "$lint_tmp" | tr -d ' ')
  unit_count=$(wc -l < "$unit_tmp" | tr -d ' ')

  check_pin=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field checkPin)
  toolchain_changed=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field toolchainChanged)
  check_shaders=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field checkShaders)
  check_particle_shaders=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field checkParticleShaders)
  check_recipes=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field checkRecipes)
  check_projects=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field checkProjects)
  check_play=$(python3 -B "$ROOT/scripts/changed_targets.py" --read-plan "$plan_json" --field checkPlay)

  skip_soaks=1
  if [ "$all_tags" -eq 1 ] || [ "${PE_INCLUDE_SOAKS:-0}" = "1" ]; then
    skip_soaks=0
  fi

  echo "==> [changed] base=${resolved_base:-HEAD} changed=$changed_count test_targets=$target_count lint_files=$lint_count unit_tests=$unit_count mode=--$test_mode skip_soaks=$skip_soaks"
  if [ "$dry_run" -eq 1 ]; then
    cat "$plan_json"
    rm -rf "$changed_dir"
    trap - EXIT INT TERM
    return 0
  fi

  if [ "$changed_count" -eq 0 ]; then
    echo "==> [changed] no changes relative to ${resolved_base:-HEAD} (pass e.g. ./scripts/check.sh --changed HEAD~1 to test recent commits)"
    rm -rf "$changed_dir"
    trap - EXIT INT TERM
    return 0
  fi

  if [ "$check_pin" = "1" ]; then
    name=$(sed -n 's/^name=//p' "$ROOT/scripts/venom.pin")
    grep -q "VENOM_TOOLCHAIN: str = \"$name\"" "$ROOT/packages/pe-script/src/compile.blood" || {
      echo "error: scripts/venom.pin and VENOM_TOOLCHAIN in packages/pe-script name different versions" >&2
      exit 1
    }
    if [ "$toolchain_changed" = "1" ]; then
      echo "==> [changed] note: scripts/venom.pin changed; run ./scripts/check.sh --fast for full workspace verification"
    fi
  fi

  if [ "$check_shaders" = "1" ]; then
    python3 -B "$ROOT/scripts/shader_texts.py" --check
    python3 -B "$ROOT/scripts/cloud_text.py" --check
  fi
  if [ "$check_particle_shaders" = "1" ]; then
    python3 -B "$ROOT/scripts/particle_shader_texts.py" --check
  fi
  if [ "$check_recipes" = "1" ]; then
    python3 -B "$ROOT/scripts/recipe_texts.py" --check
  fi
  if [ "$check_projects" = "1" ]; then
    python3 -B "$ROOT/scripts/project_texts.py" --check
  fi
  if [ "$check_play" = "1" ]; then
    python3 -B "$ROOT/scripts/play_texts.py" --check
  fi

  if [ "$target_count" -gt 0 ] || [ "$lint_count" -gt 0 ]; then
    require_venom
    python3 -B "$ROOT/scripts/native_libraries.py"
  "$ROOT/scripts/wgpu.sh"
    echo "==> [changed] venom load --stage-only + check --all-errors (packages, plugins, ffi, targets)"
    load_workspace
    run_venom_slot test check --all-errors packages/ plugins/ ffi/ targets/

    if [ "$lint_count" -gt 0 ]; then
      echo "==> [changed] venom lint ($lint_count modified .blood file(s))"
      set --
      while IFS= read -r item; do
        [ -n "$item" ] || continue
        set -- "$@" "$item"
      done < "$lint_tmp"
      # As in --fast: it exits 1 for a warning, and 2 or more when it could not look.
      lint_rc=0
      run_venom_lint_ro test --format=json "$@" > "$changed_dir/lint.json" || lint_rc=$?
      if [ "$lint_rc" -gt 1 ]; then
        echo "error: venom lint failed with exit code $lint_rc" >&2
        head -c 2000 "$changed_dir/lint.json" >&2
        exit "$lint_rc"
      fi
      strict_lint "$changed_dir/lint.json" show
      python3 -B "$ROOT/scripts/check-perf-guards.py" --root "$ROOT" --show-swallowed-errors "$changed_dir/lint.json"
    fi

    echo "==> [changed] static perf & structural guards"
    python3 -B "$ROOT/scripts/check-perf-guards.py" --root "$ROOT" --skip-lint

    if [ "$target_count" -gt 0 ]; then
      if [ "$test_mode" = "dev" ]; then
        if [ "$use_vm" -eq 1 ]; then
          export BLOOD_TEST_VM=1
        elif [ "$(uname -s)" = Darwin ]; then
          export BLOOD_DEV_BACKEND="${BLOOD_DEV_BACKEND:-llvm}"
          if [ -n "${BLOOD_LIBLLVM:-}" ] && [ -z "${BLOOD_CC:-}" ]; then
            export BLOOD_TEST_CC="${BLOOD_TEST_CC:-libllvm}"
          fi
        fi
      fi

      set --
      if [ "$skip_soaks" -eq 1 ]; then
        set -- --skip-tag soak --skip-tag gpu-bench
      fi
      while IFS= read -r item; do
        [ -n "$item" ] || continue
        set -- "$@" "$item"
      done < "$targets_tmp"

      list_rc=0
      run_venom_slot test test --list --read-only-store --all-reaching "$@" > "$list_out" 2>&1 || list_rc=$?
      if [ "$list_rc" -eq 0 ]; then
        picked=$(sed -n 's/.*picked=\([0-9][0-9]*\).*/\1/p' "$list_out" | tail -n 1)
        echo "==> [changed] venom test --$test_mode --all-reaching (${picked:-?} reaching test(s))"
        # A time for a test that is not among them is refused.
        slow="pe.every recipe gives the document that it always gave"
        if grep -qF "$slow" "$list_out"; then set -- --timeout="$slow=400" "$@"; fi
        players_rc=0
        ready_players "$list_out" || players_rc=$?
        run_venom_slot test test "--$test_mode" --all-reaching --timeout=300 "$@"
        # The other tests ran all the same, but without its players the check has not passed.
        if [ "$players_rc" -ne 0 ]; then
          echo "error: a player could not be built, see above" >&2
          exit "$players_rc"
        fi
      elif [ "$list_rc" -eq 2 ] && grep -q '^refused .*: no matching tests$' "$list_out" && ! grep -q 'unknown test target' "$list_out"; then
        if grep -q '^refused --skip-tag ' "$list_out"; then
          echo "==> [changed] 0 non-soak/gpu-bench Venom tests reached (only tagged soak/gpu-bench tests matched; re-run with --all-tags to include them)"
        else
          echo "==> [changed] 0 Venom tests reach the changed targets (type-checked & linted cleanly)"
        fi
      else
        cat "$list_out" >&2
        exit "$list_rc"
      fi
    fi
  else
    echo "==> [changed] no Venom source changes relative to ${resolved_base:-HEAD}; running fast static guards"
    python3 -B "$ROOT/scripts/check-perf-guards.py" --root "$ROOT" --skip-lint
  fi

  if [ "$unit_count" -gt 0 ]; then
    echo "==> [changed] running $unit_count modified unit test file(s)"
    while IFS= read -r ut; do
      [ -n "$ut" ] || continue
      case "$ut" in
        *.py) python3 -B "$ROOT/$ut" ;;
        *.mjs) node --test "$ROOT/$ut" ;;
      esac
    done < "$unit_tmp"
  fi

  rm -rf "$changed_dir"
  trap - EXIT INT TERM
}

run_fast() {
  require_venom
  name=$(sed -n 's/^name=//p' "$ROOT/scripts/venom.pin")
  grep -q "VENOM_TOOLCHAIN: str = \"$name\"" "$ROOT/packages/pe-script/src/compile.blood" || {
    echo "error: scripts/venom.pin and VENOM_TOOLCHAIN in packages/pe-script name different versions" >&2
    exit 1
  }
  python3 -B "$ROOT/scripts/native_libraries.py"
  "$ROOT/scripts/wgpu.sh"
  echo "==> [fast] venom load --stage-only + check --all-errors (packages, plugins, ffi, targets)"
  load_workspace
  run_venom_slot test check --all-errors packages/ plugins/ ffi/ targets/

  echo "==> [fast] venom lint correctness & static perf/structural guards (single read-only workspace lint pass)"
  lint_json=$(mktemp "$ROOT/target/check-lint-XXXXXX")
  trap 'rm -f "$lint_json"' EXIT INT TERM
  # `venom lint --format=json` exits 1 when workspace warnings exist (0=clean, 2+=tool error).
  lint_rc=0
  run_venom_lint_ro test --format=json packages/ plugins/ ffi/ targets/ > "$lint_json" || lint_rc=$?
  if [ "$lint_rc" -gt 1 ]; then
    echo "error: venom lint failed with exit code $lint_rc" >&2
    head -c 2000 "$lint_json" >&2
    exit "$lint_rc"
  fi
  strict_lint "$lint_json"
  python3 -B "$ROOT/scripts/check-perf-guards.py" --root "$ROOT" --lint-json "$lint_json"
  rm -f "$lint_json"
  trap - EXIT INT TERM

  # The check and the tests also read the files of tests, so only a non-test build finds a program
  # that accidentally depends on `*_tests.blood` or `test_deps` (and verifies native FFI link).
  # Use `--dev --lto off --fp-strict` (~3x faster, ~5x less RAM) and `.dev.raw` output paths so
  # release `.raw` caches used by `scripts/build.sh` and `scripts/native.sh` are never overwritten.
  verify_opt_flags="--dev --lto off --fp-strict"
  echo "==> [fast] venom build --dev --lto off --fp-strict (pe, player-desktop, author-worker)"
  exe=""
  is_win=0
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) exe=.exe; is_win=1 ;;
  esac
  mkdir -p "$ROOT/target/release" "$ROOT/target/native/authoring"
  pe_raw="$ROOT/target/release/engine.dev.raw$exe"
  player_raw="$ROOT/target/native/psychoengine-player.dev.raw$exe"
  author_raw="$ROOT/target/native/authoring/psychoengine-player.dev.raw$exe"
  if [ "$is_win" -eq 0 ] && [ -z "${VENOM_DB:-}" ] && [ "${PE_CHECK_PARALLEL:-1}" != "0" ]; then
    export BLOOD_JOBSERVER="${BLOOD_JOBSERVER:-1}"
    # shellcheck disable=SC2086
    run_venom_slot pe build pe.main $verify_opt_flags -o "$pe_raw" &
    pid_pe=$!
    # shellcheck disable=SC2086
    run_venom_slot player build pe_player_desktop.main $verify_opt_flags -o "$player_raw" &
    pid_player=$!
    # shellcheck disable=SC2086
    run_venom_slot authoring build pe_player_authoring.main $verify_opt_flags -o "$author_raw" &
    pid_auth=$!
    rc_pe=0; rc_player=0; rc_auth=0
    wait "$pid_pe" || rc_pe=$?
    wait "$pid_player" || rc_player=$?
    wait "$pid_auth" || rc_auth=$?
    rm -f "$pe_raw.publish.lock" "$player_raw.publish.lock" "$author_raw.publish.lock"
    if [ "$rc_pe" -ne 0 ]; then exit "$rc_pe"; fi
    if [ "$rc_player" -ne 0 ]; then exit "$rc_player"; fi
    if [ "$rc_auth" -ne 0 ]; then exit "$rc_auth"; fi
  else
    # shellcheck disable=SC2086
    run_venom_slot pe build pe.main $verify_opt_flags -o "$pe_raw"
    # shellcheck disable=SC2086
    run_venom_slot player build pe_player_desktop.main $verify_opt_flags -o "$player_raw"
    # shellcheck disable=SC2086
    run_venom_slot authoring build pe_player_authoring.main $verify_opt_flags -o "$author_raw"
    rm -f "$pe_raw.publish.lock" "$player_raw.publish.lock" "$author_raw.publish.lock"
  fi

  echo "==> [fast] texts in the program: recipes, projects, scripts and shaders"
  for script in recipe_texts project_texts play_texts shader_texts particle_shader_texts cloud_text; do
    python3 -B "$ROOT/scripts/$script.py" --check
  done

  if [ "${PE_INCLUDE_SOAKS:-0}" = "1" ]; then
    echo "==> [fast] venom test --release (all tests including @tag(\"soak\") and @tag(\"gpu-bench\"))"
    # A test that waits for its turn on the graphics card needs more than the usual 30 seconds. The one that is named
    # compiles 17 recipes one after another when the cache of scripts is empty.
    run_venom_slot test test --release --timeout=300 \
      --timeout="pe.every recipe gives the document that it always gave=400" \
      packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/player-web targets/kernel-yard targets/author-worker
  else
    echo "==> [fast] venom test --release (skipping @tag(\"soak\") and @tag(\"gpu-bench\"); set PE_INCLUDE_SOAKS=1 to include)"
    # A test that waits for its turn on the graphics card needs more than the usual 30 seconds. The one that is named
    # compiles 17 recipes one after another when the cache of scripts is empty.
    run_venom_slot test test --release --timeout=300 \
      --skip-tag soak --skip-tag gpu-bench \
      --timeout="pe.every recipe gives the document that it always gave=400" \
      packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/player-web targets/kernel-yard targets/author-worker
  fi

  echo "==> [fast] privacy check (staged tree)"
  python3 -B "$ROOT/scripts/check-privacy.py" --staged
}

run_verify() {
  require_venom
  python3 -B "$ROOT/scripts/native_libraries.py"
  "$ROOT/scripts/wgpu.sh"
  echo "==> [verify] venom test --release packages/pe-verify packages/pe-examples packages/pe-kits"
  run_venom_slot test test --release --timeout=300 \
    --skip-tag soak --skip-tag gpu-bench \
    packages/pe-verify packages/pe-examples packages/pe-kits
  echo "==> [verify] venom test --release --tag soak (workspace)"
  run_venom_slot test test --release --timeout=300 --tag soak \
    packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/player-web targets/kernel-yard targets/author-worker
}

run_strict_lint() {
  require_venom
  echo "==> [strict-lint] venom load --stage-only + lint across all {packages,plugins,ffi,targets}"
  load_workspace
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
    lint_json=$(mktemp "$ROOT/target/perf-lint-XXXXXX")
    trap 'rm -f "$lint_json"' EXIT INT TERM
    load_workspace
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
  # `run_fast` already runs `--release` tests over all of `packages/` (including `pe-verify`,
  # `pe-examples`, and `pe-kits`), skipping `@tag("soak")` unless `PE_INCLUDE_SOAKS=1`.
  run_fast
  if [ "${PE_INCLUDE_SOAKS:-0}" != "1" ]; then
    echo "==> [headless] venom test --release --tag soak (workspace)"
    run_venom_slot test test --release --timeout=300 --tag soak \
      packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/player-web targets/kernel-yard targets/author-worker
  fi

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
  if [ "${PE_SKIP_GPU_BENCH:-0}" != "1" ]; then
    require_venom
    python3 -B "$ROOT/scripts/native_libraries.py"
  "$ROOT/scripts/wgpu.sh"
    echo "==> [gpu] venom test --release --tag gpu-bench (workspace)"
    run_venom_slot test test --release --timeout=300 --tag gpu-bench \
      packages/ plugins/ ffi/ targets/pe targets/player-desktop targets/player-web targets/kernel-yard targets/author-worker
  fi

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
  --changed) run_changed "$@" ;;
  --dev|--quick) run_dev "$@" ;;
  --perf-guards) run_perf_guards "$@" ;;
  --verify) run_verify ;;
  --faults) run_faults "$@" ;;
  --tasks) run_tasks ;;
  --headless) run_headless ;;
  --gpu) run_gpu ;;
  --strict-lint) run_strict_lint ;;
  -h|--help)
    sed -n '2,16p' "$0"
    ;;
  *)
    echo "Unknown mode: $mode (use --fast, --changed, --dev, --quick, --perf-guards, --verify, --faults, --tasks, --headless, --gpu, or --strict-lint)" >&2
    exit 2
    ;;
esac
