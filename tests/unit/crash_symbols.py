"""Check how a crash report gets its function names, without a PDB."""
from pathlib import Path
import sys
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import crash_symbols as symbols

ID = "536F33B69102400B8331B07321C5F5CA"
REPORT = f"""Bell Yard stopped because of an error.

What happened: access violation in bell-yard.exe+0x10
Symbols:       {ID}1

Stack of the main thread, innermost call first
    0  bell-yard.exe+0x10
    1  bell-yard.exe+0x20
    2  ntdll.dll+0x30
"""


class Table:
    id = ID

    def name(self, offset):
        return {0x10: "first", 0x1f: "second"}.get(offset)


class CrashSymbols(unittest.TestCase):
    def test_calls_in_the_game_get_names(self):
        text = symbols.explain(REPORT, Table())
        self.assertIn("    0  bell-yard.exe+0x10  first\n    1  bell-yard.exe+0x20  second\n    2  ntdll.dll+0x30\n", text)
        self.assertIn("What happened: access violation in bell-yard.exe+0x10\n", text)

    def test_another_build_is_refused(self):
        with self.assertRaisesRegex(ValueError, "belongs to another build"):
            symbols.explain(REPORT.replace(ID, "0" * 32), Table())
        with self.assertRaisesRegex(ValueError, "names no symbols"):
            symbols.explain(REPORT.replace("Symbols:", "Other:"), Table())

    def test_rust_names_are_readable(self):
        for name, want in [("RNvMsf_NtCs30y1ZcMSlec_8pe_cloth7recordsNtB5_18EntityClothRecords9load_data", "pe_cloth::records::EntityClothRecords::load_data"),
                           ("_RNvNtCseOER2gvqSyk_11pe_vehicles5parts6update", "pe_vehicles::parts::update"), ("__acrt_rg_country", "__acrt_rg_country"), ("Run", "Run")]:
            self.assertEqual(symbols.plain(name), want)


if __name__ == "__main__":
    unittest.main()
