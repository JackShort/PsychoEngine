#!/usr/bin/env python3
"""Two compilers at work in one cache folder and one project at the same moment.

usage: two_compilers.py ROUNDS [same|own]; `own` gives each compiler a cache of its own, as the comparison.
Every answer is compared with the one the same compiler gives alone in an empty cache.
"""
import os, random, re, shutil, subprocess, sys, time
from collections import Counter
from pathlib import Path

S = Path(__file__).resolve().parent
V22 = Path.home() / ".blood/toolchains/venom-v22"
KIND = (sys.argv[3:] or ["mixed"])[0]
COMPILERS = {"v22": V22, "v23": V22 if KIND == "one" else S / "rel/n23"}
APART = KIND == "apart"
WORK = S / "two"
GOOD = "\n".join(f"fn f{i}(x: u64) -> u64 {{ x * {i} + g{i}([x, {i}]) }}\nfn g{i}(xs: Vec<u64>) -> u64 {{ let n = 0u64; for x in xs {{ n += x }}; n }}" for i in range(40))
MAIN = "namespace one\n\n" + GOOD + "\npub fn main() -> u8 { if f3(SEED) == SEED * 4 + 3 { 0 } else { 1 } }\ntest \"sum\" { assert f3(SEED) == SEED * 4 + 3 }\n"
BAD = MAIN + "\nfn wrong() -> u64 { \"no number\" }\n"


def write(root, text, seed):
    (root / "main.blood").write_text(text.replace("SEED", str(seed)))


def project(name):
    root = WORK / name
    root.mkdir(parents=True)
    (root / "package.blood").write_text('Package { name: "one", entry: "one.main" }\n')
    (root / "workspace.blood").write_text('Workspace { members: ["."] }\n')
    return root


def start(which, root, cache, verb, out):
    home = COMPILERS[which]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("BLOOD_", "VENOM_", "PE_"))}
    env.update(BLOOD_CACHE_DIR=str(cache), BLOOD_STD_STORE=str(home / "std-store"))
    args = {"check": ["check", "--all-errors"], "test": ["test", "--release"], "build": ["build", "one.main", "--dev", "-o", str(out)]}[verb]
    return subprocess.Popen([str(home / "venom"), *args], cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def answer(text, code):
    """What has to be the same: the exit code, each error with its place, and the count of tests."""
    kept = sorted(set(re.findall(r"rejected \w+|error: [^\n]*|\d+ passed|\d+ failed|one:\w+", re.sub(r"\x1b\[[0-9;]*m", "", text))))
    return code, tuple(kept)


def main():
    rounds, mode = int(sys.argv[1]), (sys.argv[2:] or ["same"])[0]
    shutil.rmtree(WORK, ignore_errors=True)
    random.seed(5)
    right = {}
    for which in COMPILERS:
        for kind, text in (("good", MAIN), ("bad", BAD)):
            for verb in ("check", "test", "build"):
                root, cache = project(f"alone-{which}-{kind}-{verb}"), WORK / f"cache-alone-{which}-{kind}-{verb}"
                cache.mkdir(mode=0o700)
                write(root, text, 7)
                p = start(which, root, cache, verb, root / "out")
                said, _ = p.communicate()
                right[which, kind, verb] = answer(said, p.returncode)
                print("alone", which, kind, verb, right[which, kind, verb])
    root, odd, n = project("shared"), Counter(), 0
    roots = {w: (project(f"shared-{w}") if APART else root) for w in COMPILERS}
    caches = {w: WORK / ("cache" if mode == "same" else f"cache-{w}") for w in COMPILERS}
    for c in set(caches.values()):
        c.mkdir(mode=0o700)
    for r in range(rounds):
        kind, seed = random.choice(["good", "bad"]), random.randrange(1, 9)
        for at in set(roots.values()): write(at, MAIN if kind == "good" else BAD, seed)
        jobs = []
        for which in random.sample(list(COMPILERS), 2) * 2:
            verb = random.choice(["check", "test", "build"])
            out = roots[which] / f"out-{which}-{len(jobs)}"
            jobs.append((which, verb, out, start(which, roots[which], caches[which], verb, out)))
            time.sleep(random.choice([0, 0, 0.02, 0.05, 0.1]))
        for which, verb, out, p in jobs:
            said, _ = p.communicate()
            n += 1
            got = answer(said, p.returncode)
            if got != right[which, kind, verb]:
                first = next((l for l in said.splitlines() if "error" in l or "rejected" in l), said[:200])
                odd[f"{which} {kind} {verb}: exit {p.returncode}: {first[:170]}"] += 1
            elif verb == "build" and kind == "good" and subprocess.run([str(out)]).returncode != 0:
                odd[f"{which} {kind} build: THE PROGRAM IS WRONG"] += 1
    print(f"{mode}: {n} answers, {sum(odd.values())} differ")
    for text, k in odd.most_common():
        print(f"  {k} x {text}")


main()
