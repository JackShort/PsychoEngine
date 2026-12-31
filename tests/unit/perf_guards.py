"""Unit tests for CI performance & structural guards (scripts/check-perf-guards.py)."""
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("check_perf_guards", ROOT / "scripts/check-perf-guards.py")
guards = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guards)


class LintReport(unittest.TestCase):
    def test_a_lint_that_was_refused_does_not_pass(self):
        why = "the store cannot be opened: store recovery failed: DiskFault.Corrupt"
        said = {"route": "query-v2", "ok": False, "error": "host_refused", "message": why}
        result = guards.guard_venom_lint(ROOT, lint_data=said)
        self.assertFalse(result["ok"])
        self.assertIn(why, result["violations"][0]["message"])

    def test_a_report_without_findings_passes(self):
        said = {"schema_version": 1, "count": 0, "errors": 0, "warnings": 0, "advice": 0, "findings": []}
        self.assertTrue(guards.guard_venom_lint(ROOT, lint_data=said)["ok"])

    def test_a_swallowed_error_above_the_cap_names_its_added_line(self):
        def git(*args):
            subprocess.run(["git", "-C", tmp, "-c", "user.name=t", "-c", "user.email=t@example.com", *args], check=True, capture_output=True)

        with tempfile.TemporaryDirectory(prefix="pe-swallowed-") as tmp, \
                patch.dict(guards.SWALLOWED_ERRORS_BY_PKG, {"packages/world": 1}):
            old = Path(tmp) / "packages/world/src/old.blood"
            old.parent.mkdir(parents=True)
            old.write_text("a\nb\n", encoding="utf-8")
            git("init", "-q")
            git("add", ".")
            git("commit", "-qm", "base")
            old.write_text("a\nb\nc\n", encoding="utf-8")
            (old.parent / "fresh.blood").write_text("a\n", encoding="utf-8")

            def report(*sites):
                rows = [{"rule": "silent_catch", "severity": "warning", "message": "drops the failure",
                         "span": {"file": f"packages/world/src/{name}.blood", "line": line}} for name, line in sites]
                return guards.guard_venom_lint(Path(tmp), lint_data={"warnings": len(rows), "findings": rows})

            self.assertTrue(report(("old", 1))["ok"])
            bad = report(("old", 1), ("old", 3), ("fresh", 1))
            self.assertFalse(bad["ok"])
            said = bad["violations"][0]["message"]
            self.assertIn("3 > cap 1", said)
            self.assertIn("old.blood:3", said)
            self.assertIn("fresh.blood:1", said)
            self.assertNotIn("old.blood:1", said)

    def test_every_venom_has_its_own_store(self):
        with patch.dict(os.environ):
            os.environ.pop("VENOM_DB", None)
            stores = {guards.resolve_venom_toolchain(ROOT, f"/toolchains/{name}/venom", None)[2] for name in ("venom-v16", "venom-v17")}
        self.assertEqual(len(stores), 2)


class FileLocRatchet(unittest.TestCase):
    def test_new_file_over_800_loc_fails_and_exact_800_passes(self):
        with tempfile.TemporaryDirectory(prefix="pe-loc-guard-") as tmp:
            root = Path(tmp)
            ok_file = root / "packages/world/src/at_800.blood"
            ok_file.parent.mkdir(parents=True, exist_ok=True)
            ok_file.write_text("namespace world\n" + ("// line\n" * 799), encoding="utf-8")
            res_ok = guards.guard_file_loc_ratchet(root)
            self.assertTrue(res_ok["ok"], res_ok["violations"])

            bad_file = root / "packages/world/src/over_800.blood"
            bad_file.write_text("namespace world\n" + ("// line\n" * 800), encoding="utf-8")
            res_bad = guards.guard_file_loc_ratchet(root)
            self.assertFalse(res_bad["ok"])
            self.assertEqual(len(res_bad["violations"]), 1)
            self.assertEqual(res_bad["violations"][0]["rule"], "new_file_exceeds_max_loc")
            self.assertEqual(res_bad["violations"][0]["loc"], 801)

    def test_legacy_file_at_ceiling_passes_and_plus_one_fails(self):
        sample_rel, sample_cap = "packages/world/src/listed.blood", 900
        with patch.dict(guards.LEGACY_MAX_FILE_LOC, {sample_rel: sample_cap}), \
                tempfile.TemporaryDirectory(prefix="pe-loc-legacy-") as tmp:
            root = Path(tmp)
            p = root / sample_rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text("// line\n" * sample_cap, encoding="utf-8")
            res_ok = guards.guard_file_loc_ratchet(root)
            self.assertTrue(res_ok["ok"], res_ok["violations"])

            p.write_text("// line\n" * (sample_cap + 1), encoding="utf-8")
            res_bad = guards.guard_file_loc_ratchet(root)
            self.assertFalse(res_bad["ok"])
            self.assertEqual(res_bad["violations"][0]["rule"], "legacy_file_loc_regression")
            self.assertEqual(res_bad["violations"][0]["loc"], sample_cap + 1)

    def test_generated_files_count_and_test_files_do_not(self):
        with tempfile.TemporaryDirectory(prefix="pe-loc-skip-") as tmp:
            root = Path(tmp)
            big = "namespace world\n" + ("// line\n" * 1000)
            generated = [
                "packages/render/src/shader_files.blood",
                "packages/world/src/from_texts.blood",
                "plugins/fluid-studio/src/guide_text.blood",
                "plugins/vfx/src/shaders_text.blood",
            ]
            for rel in (*generated, "packages/world/src/huge_tests.blood", "targets/pe/tests/helper.blood"):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(big, encoding="utf-8")
            res = guards.guard_file_loc_ratchet(root)
            self.assertEqual(sorted(v["file"] for v in res["violations"]), generated)
            self.assertEqual(res["stats"]["scanned_files"], len(generated))

    def test_no_file_is_excused_from_the_limit(self):
        self.assertEqual(guards.LEGACY_MAX_FILE_LOC, {})


class AuthoringRenderIsolation(unittest.TestCase):
    def test_catches_direct_and_transitive_render_leaks_from_pe_engine_and_stock(self):
        with tempfile.TemporaryDirectory(prefix="pe-auth-render-") as tmp:
            root = Path(tmp)
            def write_pkg(rel, body):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(body, encoding="utf-8")

            write_pkg("packages/render/package.blood", 'Package { name: "render" deps: [] }\n')
            write_pkg("plugins/ocean/package.blood", 'Package { name: "pe-ocean" deps: [Dep { name: "render" }] }\n')
            write_pkg("packages/pe-stock/package.blood", 'Package { name: "pe-stock" deps: [Dep { name: "pe-ocean" }] }\n')
            write_pkg("packages/engine/package.blood", 'Package { name: "engine" deps: [] test_deps: [Dep { name: "render" }] }\n')
            write_pkg("targets/pe/package.blood", 'Package { name: "pe" deps: [Dep { name: "pe-stock" }] }\n')

            res = guards.guard_core_plugin_dependency_hygiene(root)
            self.assertFalse(res["ok"])
            roots_hit = {v["package"] for v in res["violations"] if v["rule"] == "authoring_pulls_render"}
            self.assertEqual(roots_hit, {"pe", "engine", "pe-stock"})


if __name__ == "__main__":
    unittest.main()
