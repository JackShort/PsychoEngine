"""Check how a crash report gets its function names, without a PDB."""
from pathlib import Path
import struct
import sys
import tempfile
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
        with self.assertRaisesRegex(ValueError, "belong to another build"):
            symbols.explain(REPORT.replace(ID, "0" * 32), Table())
        with self.assertRaisesRegex(ValueError, "names no symbols"):
            symbols.explain(REPORT.replace("Symbols:", "Other:"), Table())

    def test_a_mac_program_names_its_calls(self):
        base, names = 0x100000000, b"\0_early\0__RNvNtCseOER2gvqSyk_11pe_vehicles5parts6update\0_source\0"
        text, table = 32+72+24+24, 32+72+24+24+len(names)
        entry = lambda name, kind, at: struct.pack("<IBBHQ", names.index(name), kind, 1, 0, at)
        # The last one is for debuggers, so it is no function.
        found = entry(b"__RNv", 0xe, base+0x40) + entry(b"_early", 0xf, base+0x10) + entry(b"_source", 0x2e, base+0x50)
        program = (struct.pack("<8I", symbols.MACH, 0, 0, 2, 3, 120, 0, 0) + struct.pack("<II16s6Q", 0x19, 72, b"__TEXT", base, 0x1000, 0, 0, 0, 0)[:72]
                   + struct.pack("<II16s", 0x1b, 24, bytes.fromhex(ID)) + struct.pack("<6I", 2, 24, table, 3, text, len(names)) + names + found)
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder)/"player"
            file.write_bytes(program)
            table = symbols.Mach(file)
        self.assertEqual((table.id, table.name(0x0f), table.name(0x3f), table.name(0x60)), (ID, None, "early", "pe_vehicles::parts::update"))
        report = REPORT.replace(ID+"1", ID+" (bell-yard)").replace("bell-yard.exe", "bell-yard").replace("ntdll.dll+0x30", "libsystem_c.dylib+0x30  abort")
        named = symbols.explain(report, table)
        self.assertIn("    0  bell-yard+0x10  early\n    1  bell-yard+0x20  early\n    2  libsystem_c.dylib+0x30  abort\n", named)

    def test_a_profile_names_functions_and_their_time(self):
        class Names(Table):
            def name(self, offset):
                return {0xf: "tick", 0x1f: "solve", 0x20: "solve", 0x30: "push"}.get(offset)
        at = lambda offset: f"???  (in game)  load address 0x100000000 + {offset}  [0x100000010]"
        text = "\n".join([
            "Analysis of sampling game (pid 1) every 1 millisecond", "Call graph:", "    10 Thread_1   main", f"    + 10 {at('0x10')}",
            f"    +   7 {at('0x20')}", f"    +   ! 2 {at('0x30')}", "    +   3 __ulock_wait2  (in libsystem_kernel.dylib) + 8  [0x1]",
            "    10 Thread_2", "    + 10 __psynch_cvwait  (in libsystem_kernel.dylib) + 8  [0x1]", "", "Total number in stack (recursive counted multiple, when >=5):",
            "Binary Images:", f"    0x100000000 - 0x100000fff +game (0) <{ID[:8]}-{ID[8:12]}-{ID[12:16]}-{ID[16:20]}-{ID[20:]}> /game"])
        named = symbols.profile(text, Names())
        self.assertIn("      5           7  solve\n      2           2  push\n", named)
        self.assertIn("      7  10  Thread_1   main\n      0  10  Thread_2\n", named)
        self.assertIn("    +   ! 2 push  (in game)  [0x100000010]\n", named)
        with self.assertRaisesRegex(ValueError, "belong to no program"):
            symbols.profile(text.replace(ID[:8], "00000000"), Names())

    def test_what_one_thread_does_alone(self):
        h = "$" + "0" * 32
        tick, solve, share = f"blood$world_world.Arcade.tick_0123456789ab{h}", f"blood$world_world.solve{h}", f"blood$std.sync.SimPool.par_ranges_ab12cd{h}"
        calls = [(4, 100, "start"), (6, 100, tick), (8, 70, solve), (10, 40, share), (12, 40, solve), (10, 20, f"blood$world_world.joints{h}"),
                 (8, 10, "__ulock_wait2"), (8, 20, share), (10, 15, f"blood$world_world.bones{h}")]
        self.assertEqual(symbols.alone(calls), (30, ["     30  solve", "     20    joints"]))
        self.assertIsNone(symbols.alone(calls[:3]))
        self.assertIsNone(symbols.alone([(4, 9, f"blood$std.rt.sim_pool_worker_loop{h}"), (6, 9, share)]))

    def test_rust_names_are_readable(self):
        for name, want in [("RNvMsf_NtCs30y1ZcMSlec_8pe_cloth7recordsNtB5_18EntityClothRecords9load_data", "pe_cloth::records::EntityClothRecords::load_data"),
                           ("_RNvNtCseOER2gvqSyk_11pe_vehicles5parts6update", "pe_vehicles::parts::update"), ("__acrt_rg_country", "__acrt_rg_country"), ("Run", "Run")]:
            self.assertEqual(symbols.plain(name), want)


if __name__ == "__main__":
    unittest.main()
