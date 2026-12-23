#!/usr/bin/env python3
"""Put function names into a crash report of an exported Windows game.

A report holds the calls as program and offset, because an exported game has
no symbols. They are in psychoengine_player.pdb, which scripts/native.sh puts
beside the player. Keep that file for each version you ship.

Usage: crash_symbols.py REPORT [--pdb FILE]
"""
import argparse
import ctypes as c
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
BASE = 0x10000000


class Module(c.Structure):
    _fields_ = [("size", c.c_uint32), ("base", c.c_uint64), ("image", c.c_uint32), ("stamp", c.c_uint32), ("sum", c.c_uint32),
                ("count", c.c_uint32), ("kind", c.c_int), ("name", c.c_wchar * 32), ("file", c.c_wchar * 256), ("loaded", c.c_wchar * 256),
                ("pdb", c.c_wchar * 256), ("signature", c.c_uint32), ("data", c.c_wchar * 780), ("old", c.c_uint32), ("guid", c.c_uint32 * 4), ("age", c.c_uint32),
                ("rest", c.c_uint32 * 9)]


class Symbol(c.Structure):
    _fields_ = [("size", c.c_uint32), ("type", c.c_uint32), ("reserved", c.c_uint64 * 2), ("index", c.c_uint32), ("length", c.c_uint32),
                ("base", c.c_uint64), ("flags", c.c_uint32), ("value", c.c_uint64), ("address", c.c_uint64), ("register", c.c_uint32),
                ("scope", c.c_uint32), ("tag", c.c_uint32), ("name_length", c.c_uint32), ("name_max", c.c_uint32), ("name", c.c_wchar * 1024)]


class Pdb:
    def __init__(self, path):
        self.help = c.WinDLL("dbghelp", use_last_error=True)
        self.help.SymLoadModuleExW.restype = c.c_uint64
        self.help.SymLoadModuleExW.argtypes = [c.c_void_p, c.c_void_p, c.c_wchar_p, c.c_wchar_p, c.c_uint64, c.c_uint32, c.c_void_p, c.c_uint32]
        self.help.SymGetModuleInfoW64.argtypes = [c.c_void_p, c.c_uint64, c.c_void_p]
        self.help.SymFromAddrW.argtypes = [c.c_void_p, c.c_uint64, c.c_void_p, c.c_void_p]
        self.help.SymInitializeW.argtypes = [c.c_void_p, c.c_wchar_p, c.c_int]
        # Undecorated names, and never a download from a symbol server.
        self.help.SymSetOptions(0x2 | 0x80000)
        ok = self.help.SymInitializeW(1, str(path.parent), 0) and self.help.SymLoadModuleExW(1, None, str(path), None, BASE, 0x7000000, None, 0)
        info = Module(size=c.sizeof(Module))
        if not ok or not self.help.SymGetModuleInfoW64(1, BASE, c.byref(info)):
            raise ValueError(f"cannot read {path} (error {c.get_last_error()})")
        a, b, d, e = info.guid
        swap = lambda v: int.from_bytes(v.to_bytes(4, "little"), "big")
        self.id = f"{a:08X}{(b & 0xffff) << 16 | b >> 16:08X}{swap(d):08X}{swap(e):08X}"

    def name(self, offset):
        found, past = Symbol(size=88, name_max=1023), c.c_uint64()
        if not self.help.SymFromAddrW(1, BASE + offset, c.byref(past), c.byref(found)):
            return None
        return plain(found.name)


def plain(name):
    """The parts of a Rust name in the order a reader needs. Types it was made for follow at the end."""
    if not re.match(r"_?R[A-Z]", name):
        return name
    parts, at = [], name.index("R") + 1
    while at < len(name):
        # Hashes of crates, counts of equal names and references to an earlier part say nothing.
        skip = re.compile(r"(?:Cs|[BsL])[0-9A-Za-z]*?_").match(name, at)
        part = re.compile(r"(\d+)_?").match(name, at)
        if skip:
            at = skip.end()
        elif part:
            at = part.end() + int(part[1])
            parts.append(name[part.end():at])
        else:
            at += 1
    return "::".join(p for p in parts if p) or name


def explain(text, pdb):
    """The report with a name after each address in the game's own program."""
    # The ID ends with a count of the times the PDB was written, which the file itself may not keep.
    wanted = re.search(r"^Symbols: +([0-9A-F]{32})", text, re.M)
    if not wanted:
        raise ValueError("this report names no symbols, so it is not from a Windows game")
    if wanted[1] != pdb.id:
        raise ValueError(f"this PDB belongs to another build of the player. The report needs {wanted[1]}, and this is {pdb.id}")
    out = []
    for line in text.splitlines():
        call = re.match(r" +(\d+)  .+\.exe\+0x([0-9a-f]+)$", line)
        if call:
            # A caller's address is the one after its call.
            name = pdb.name(int(call[2], 16) - (call[1] != "0"))
            line += "  " + name if name else ""
        out.append(line)
    return "\n".join(out) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("report", type=Path)
    parser.add_argument("--pdb", type=Path, default=ROOT / "target/native/psychoengine_player.pdb")
    args = parser.parse_args()
    if sys.platform != "win32":
        raise ValueError("reading a PDB needs Windows")
    if not args.pdb.is_file():
        raise ValueError(f"there is no {args.pdb}. Build the player with scripts/native.sh, or name the PDB you kept with --pdb")
    sys.stdout.write(explain(args.report.read_text(encoding="utf-8"), Pdb(args.pdb.resolve())))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit("Cannot read the report: " + str(error))
