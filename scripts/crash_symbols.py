#!/usr/bin/env python3
"""Put function names into a crash report or a profile of a game.

A report holds the calls as program and offset, because an exported game has
no symbols. They are in psychoengine_player.pdb or, for a Mac, in
psychoengine-player.symbols. scripts/native.sh puts that file beside the
player. Keep it for each version you ship. On a Mac those of the last builds
also stay in target/symbols, where the report's own one is found by itself.

A profile that macOS writes with `sample PID SECONDS -file REPORT` is told
apart by itself. The functions come first, by the time each spent, then what
each thread did alone that also shares work with helpers, then the calls of
every thread. `pe profile` takes one and reads it.

Usage: crash_symbols.py REPORT [--symbols FILE]
"""
import argparse
import bisect
import collections
import ctypes as c
import functools
import os
from pathlib import Path
import re
import struct
import sys

import release_env

ROOT = Path(__file__).resolve().parents[1]
KEPT = ROOT / "target/symbols"
KEPT_BUILDS = 8
BASE = 0x10000000
MACH = 0xfeedfacf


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


class Mach:
    """The names in a macOS program that still has them. Any computer can read them."""
    def __init__(self, path):
        data = path.read_bytes()
        self.id, self.at, self.names = None, [], []
        magic, commands = struct.unpack_from("<I12xI", data) if len(data) > 32 else (0, 0)
        if magic != MACH:
            raise ValueError(f"{path} is not a program for macOS")
        base, found, at = 0, [], 32
        for _ in range(commands):
            kind, size = struct.unpack_from("<II", data, at)
            if kind == 0x1b:  # LC_UUID
                self.id = data[at+8:at+24].hex().upper()
            elif kind == 0x19 and data[at+8:at+24].rstrip(b"\0") == b"__TEXT":  # LC_SEGMENT_64
                base, = struct.unpack_from("<Q", data, at+24)
            elif kind == 2:  # LC_SYMTAB
                table, count, texts, _ = struct.unpack_from("<4I", data, at+8)
                for text, what, _, _, value in struct.iter_unpack("<IBBHQ", data[table:table+16*count]):
                    # Those in a section, without what only a debugger needs.
                    if what & 0xe == 0xe and not what & 0xe0:
                        start = texts + text
                        found.append((value, data[start:data.index(b"\0", start)].decode("utf-8", "replace")))
            at += size
        for value, name in sorted(found):
            self.at.append(value-base)
            self.names.append(name.removeprefix("_"))

    def name(self, offset):
        i = bisect.bisect_right(self.at, offset) - 1
        return plain(self.names[i]) if i >= 0 else None


def keep(path, folder=KEPT, most=KEPT_BUILDS):
    """Files the names of a build under the ID that its reports carry, and lets go of the oldest."""
    with path.open("rb") as file:
        data = file.read(1 << 16)
    at = 32
    for _ in range(struct.unpack_from("<I", data, 16)[0]):
        kind, size = struct.unpack_from("<II", data, at)
        if kind == 0x1b:  # LC_UUID
            folder.mkdir(parents=True, exist_ok=True)
            there = folder / (data[at+8:at+24].hex().upper() + ".symbols")
            there.unlink(missing_ok=True)
            release_env.clone_file(path, there)
            os.utime(there)
            break
        at += size
    builds = sorted(folder.glob("*.symbols"), key=lambda p: p.stat().st_mtime, reverse=True)
    for old in builds[most:]:
        old.unlink(missing_ok=True)


def kept_for(text, folder=KEPT):
    """The names that were kept for the build in a report, if it is one of the last."""
    for found in re.finditer(r"^Symbols: +([0-9A-F]{32})|<([0-9A-F]{8}(?:-[0-9A-F]{4}){3}-[0-9A-F]{12})>", text, re.M):
        path = folder / ((found[1] or found[2]).replace("-", "") + ".symbols")
        if path.is_file():
            return path
    return None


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


def explain(text, symbols):
    """The report with a name after each address in the game's own program."""
    # On Windows the ID ends with a count of the times the PDB was written, which the file itself may
    # not keep. On a Mac the program's name follows, because it has no ending.
    wanted = re.search(r"^Symbols: +([0-9A-F]{32})[0-9A-F]*(?: \((.+)\))?$", text, re.M)
    if not wanted:
        raise ValueError("this report names no symbols, so it is not from a game on Windows or macOS")
    if wanted[1] != symbols.id:
        raise ValueError(f"these symbols belong to another build of the player. The report needs {wanted[1]}, and this is {symbols.id}")
    program = re.escape(wanted[2]) if wanted[2] else r".+\.exe"
    out = []
    for line in text.splitlines():
        call = re.match(rf" +(\d+)  {program}\+0x([0-9a-f]+)$", line)
        if call:
            # A caller's address is the one after its call.
            name = symbols.name(int(call[2], 16) - (call[1] != "0"))
            line += "  " + name if name else ""
        out.append(line)
    return "\n".join(out) + "\n"


# Where threads wait for work or for each other
IDLE = re.compile(r"(__ulock_wait|__psynch|semaphore_|mach_msg|kevent|__select|poll\b|__workq_kernreturn|__semwait|swtch|nanosleep|read$|__read_nocancel|start_wqthread)")


# Work that a thread shares with its helpers, and what a helper itself runs
SHARED = re.compile(r"\b(?:Sim|Prepare)Pool\.|\b(?:sim|prepare)_pool_")
HELPER = re.compile(r"_pool_worker")
ALONE_SHARE = 0.02


def short(name):
    """A function without its package and without the marks of the types it was made for."""
    name = re.sub(r"(?:_[0-9a-f]{6,})?\$[0-9a-f]{32}.*$", "", name)
    return re.sub(r"^blood\$\w+?\.(?=\w)", "", name)


def alone(calls):
    """What a thread did while its helpers had nothing to do: `(samples, lines)`, or None if it never shares work.
    `calls` are its rows, each `(depth, samples, name)`. What it waits for is left out, and so is a function
    that only passes on to a single other one."""
    if any(HELPER.search(name) for _, _, name in calls) or not any(SHARED.search(name) for _, _, name in calls):
        return None
    top, skip = ["", 0, {}], None
    stack = [(-1, top)]
    for depth, count, name in calls:
        if skip is not None and depth > skip:
            continue
        skip = None
        while stack[-1][0] >= depth:
            stack.pop()
        if SHARED.search(name) or IDLE.match(name):
            skip = depth
            for node in {id(node): node for _, node in stack}.values():
                node[1] -= count
            continue
        name, parent = short(name), stack[-1][1]
        if parent is top:
            top[1] += count
        if name != parent[0]:
            node = parent[2].setdefault(name, [name, 0, {}])
            node[1] += count
            parent = node
        stack.append((depth, parent))
    lines = []

    def show(node, level):
        for name, count, inner in sorted(node[2].values(), key=lambda row: -row[1]):
            if count < max(1, top[1] * ALONE_SHARE):
                continue
            passes_on = any(row[1] >= count * 0.97 for row in inner.values())
            if not passes_on:
                lines.append(f"{count:7}  {'  ' * level}{name}")
            show([name, count, inner], level + (not passes_on))

    show(top, 0)
    return top[1], lines


def profile(text, symbols, rows=60):
    """What `sample` wrote about the game's own program, with the time each function spent."""
    # The list names an app by its bundle, and the calls name its file.
    image = next((m[2] for m in re.finditer(r"^ +0x[0-9a-f]+ - +0x[0-9a-f]+ .*<([0-9A-F-]{36})> .*?([^/\n]+)$", text, re.M)
                  if m[1].replace("-", "") == symbols.id), None)
    if image is None:
        raise ValueError(f"these symbols, {symbols.id}, belong to no program in this profile")
    # Several threads and calls stand at the same place, and a place has one name.
    names = functools.lru_cache(None)(lambda at: symbols.name(at) or hex(at))
    place = re.compile(rf"\?\?\?  \(in {re.escape(image)}\)  load address 0x[0-9a-f]+ \+ 0x([0-9a-f]+)")
    start, end = text.index("Call graph:"), text.index("Total number in stack")
    head, tree, out = text[:start], text[start:end].splitlines(), []
    rows_of = [re.match(r"^([ +!:|]*)(\d+) (.*)$", line) for line in tree]
    own, whole, threads, stack, calls_of = collections.Counter(), collections.Counter(), [], [], []
    for i, line in enumerate(tree):
        row = rows_of[i]
        if not row:
            out.append(line)
            continue
        depth, count = len(row[1]), int(row[2])
        below = rows_of[i+1] if i + 1 < len(tree) else None
        # A caller's address is the one after its call.
        calls = below is not None and len(below[1]) > depth
        line = place.sub(lambda m: f"{names(int(m[1], 16) - calls)}  (in {image})", line)
        out.append(line)
        if re.match(r" *\d+ Thread_", line):
            threads.append([row[3], count, 0])
            calls_of.append([])
            stack = []
            continue
        while stack and stack[-1][0] >= depth:
            stack.pop()
        name = re.sub(r"  \(in .*", "", re.match(r"^[ +!:|]*\d+ (.*)$", line)[1])
        if name not in (n for _, n in stack):
            whole[name] += count
        if calls_of:
            calls_of[-1].append((depth, count, name))
        # What a function spent itself is what its calls leave.
        for spent, sign in ((name, 1), (stack[-1][1] if stack else None, -1)):
            if spent and IDLE.match(spent):
                threads[-1][2] += sign * count
            elif spent:
                own[spent] += sign * count
        stack.append((depth, name))
    table = [f"Samples of functions at work, {sum(own.values())} in all. A thread that waits is left out.", "", "    own  with calls  function"]
    table += [f"{count:7}  {whole[name]:10}  {name}" for name, count in own.most_common(rows) if count]
    table += ["", "   busy  of  thread"] + [f"{count-idle:7}  {count}  {name}" for name, count, idle in threads]
    for (name, count, idle), calls in zip(threads, calls_of):
        if found := alone(calls):
            table += ["", f"  alone  {name}: {found[0]} of {count - idle} busy samples, while its helpers had nothing to do", *found[1]]
    return "\n".join([*table, "", head.rstrip(), "", *out]) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("report", type=Path)
    kept = "psychoengine_player.pdb" if sys.platform == "win32" else "psychoengine-player.symbols"
    parser.add_argument("--symbols", "--pdb", type=Path)
    args = parser.parse_args()
    text = args.report.read_text(encoding="utf-8", errors="replace")
    args.symbols = args.symbols or kept_for(text) or ROOT / "target/native" / kept
    if not args.symbols.is_file():
        raise ValueError(f"there is no {args.symbols}. Build the player with scripts/native.sh, or name the file you kept with --symbols")
    with args.symbols.open("rb") as file:
        mac = file.read(4) == MACH.to_bytes(4, "little")
    if not mac and sys.platform != "win32":
        raise ValueError("reading a PDB needs Windows")
    read = Mach if mac else Pdb
    named = profile if text.startswith("Analysis of sampling") else explain
    sys.stdout.write(named(text, read(args.symbols.resolve())))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit("Cannot read the report: " + str(error))
