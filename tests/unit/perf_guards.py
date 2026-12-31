"""The guards on lint findings (scripts/check-perf-guards.py) fail when there was no lint."""
import importlib.util
import os
from pathlib import Path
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

    def test_every_venom_has_its_own_store(self):
        with patch.dict(os.environ):
            os.environ.pop("VENOM_DB", None)
            stores = {guards.resolve_venom_toolchain(ROOT, f"/toolchains/{name}/venom", None)[2] for name in ("venom-v16", "venom-v17")}
        self.assertEqual(len(stores), 2)


if __name__ == "__main__":
    unittest.main()
