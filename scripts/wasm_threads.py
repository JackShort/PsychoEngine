#!/usr/bin/env python3
"""Atomics build adapter for Venom's freestanding wasm32 backend.

The compiler still emits and checks every function. The opt-in build supplies
the missing WebAssembly thread primitives for the two scoped worker leaves and
for the two functions through which all of `std.sync.SimPool` reaches its
threads, and coordinates the freestanding allocator. Native and ordinary WebAssembly builds
do not use this adapter.
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent


def become(program, args):
    """Run `program` in place of this one."""
    if os.name == "nt":
        # An exec on Windows ends this process at once, and the compiler would go on
        # before the program has written anything.
        raise SystemExit(subprocess.call([program, *args]))
    os.execvp(program, [program, *args])


def checked_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"unexpected Venom WebAssembly ABI for {old}")
    return text.replace(old, new)


# The size classes of wasm_threads.ll are the bins of the heap, and it takes blocks from them.
HEAP_BINS = """define private i32 @__blood_wasm_bin(i32 %sz) readnone #0 {
entry:
  %sm = icmp ult i32 %sz, 512
  br i1 %sm, label %exact, label %tlsf
exact:
  %eb = lshr i32 %sz, 4
  ret i32 %eb
tlsf:
  %lz = call i32 @llvm.ctlz.i32(i32 %sz, i1 true)
  %fl = sub i32 24, %lz
  %sh = add i32 %fl, 3
  %sr = lshr i32 %sz, %sh
  %sl = and i32 %sr, 15
  %fl4 = shl i32 %fl, 4
  %b = or i32 %fl4, %sl
  ret i32 %b
}"""


def lock_runtime(ir):
    for text in (HEAP_BINS, "@__blood_wasm_bins = private global [400 x i32] zeroinitializer",
                 "define private i32 @__blood_wasm_find_bin(i32 %start, i32 %fl_ok) #0 {"):
        checked_once(ir, text, text)
    names = ("__blood_wasm_alloc", "__blood_wasm_free", "realloc")
    wrappers = (
        ("private noalias ptr", "i32 %size, i32 %align", "ptr", "pe_alloc"),
        ("private void", "ptr %p", "void", "pe_free"),
        ("hidden ptr", "ptr %p, i32 %bytes", "ptr", "pe_realloc"),
    )
    for name, (result, args, kind, target) in zip(names, wrappers):
        old = f"define {result} @{name}({args}) #0 {{"
        ir = checked_once(ir, old, f"define private {kind} @pe_unlocked_{name}({args}) #0 {{")
        assign = "%result = " if kind == "ptr" else ""
        value = "ptr %result" if kind == "ptr" else "void"
        ir += f"""
{old}
  {assign}tail call {kind} @{target}({args})
  ret {value}
}}
"""
    start = ir.index("define private ptr @pe_unlocked_realloc(")
    end = ir.index("\n}", start)
    body = ir[start:end]
    for name in names[:2]:
        body = body.replace(f"@{name}(", f"@pe_unlocked_{name}(")
    if any(f"@{fn}(" in body for fn in ("malloc", "calloc", "realloc", "free")):
        raise ValueError("realloc calls the shared heap recursively")
    ir = ir[:start] + body + ir[end:]

    # Atomize the 3 adjacent-block PREV_USED (bit 1) updates so lock-free
    # `load atomic i32 monotonic` in @pe_block_bytes is race-free under #11388's 8B header.
    ir = checked_once(
        ir,
        """set_hdr:
  %np = inttoptr i32 %end to ptr
  %nt = load i32, ptr %np, align 4
  %set = or i32 %nt, 2
  store i32 %set, ptr %np, align 4
  ret void""",
        """set_hdr:
  %np = inttoptr i32 %end to ptr
  %pu_old0 = atomicrmw or ptr %np, i32 2 monotonic, align 4
  ret void""",
    )
    ir = checked_once(
        ir,
        """mark:
  %ep = inttoptr i32 %end to ptr
  %et = load i32, ptr %ep, align 4
  %et2 = and i32 %et, -3
  store i32 %et2, ptr %ep, align 4
  ret void""",
        """mark:
  %ep = inttoptr i32 %end to ptr
  %et_old = atomicrmw and ptr %ep, i32 -3 monotonic, align 4
  ret void""",
    )
    ir = checked_once(
        ir,
        """  %fend = add i32 %fhead, %fsz
  %fep = inttoptr i32 %fend to ptr
  %fet = load i32, ptr %fep, align 4
  %fet2 = or i32 %fet, 2
  store i32 %fet2, ptr %fep, align 4
  ret ptr %fnp""",
        """  %fend = add i32 %fhead, %fsz
  %fep = inttoptr i32 %fend to ptr
  %fet_old = atomicrmw or ptr %fep, i32 2 monotonic, align 4
  ret ptr %fnp""",
    )
    # In threaded builds, another thread can bump and recycle a block into its cache
    # between an unlocked @__blood_wasm_bump load and @__blood_wasm_alloc; always zero.
    ir = checked_once(
        ir,
        """alloc:
  %n32 = trunc i64 %tot to i32
  %old_top = load i32, ptr @__blood_wasm_bump, align 4
  %p = call ptr @__blood_wasm_alloc(i32 %n32, i32 16)
  %null = icmp eq ptr %p, null
  br i1 %null, label %oom, label %zero
zero:
  %ua = ptrtoint ptr %p to i32
  %has_dirty = icmp ult i32 %ua, %old_top
  %span = sub i32 %old_top, %ua
  %dlen0 = select i1 %has_dirty, i32 %span, i32 0
  %zlen = call i32 @llvm.umin.i32(i32 %dlen0, i32 %n32)
  %nz = icmp ne i32 %zlen, 0
  br i1 %nz, label %fill, label %done
fill:
  call void @llvm.memset.p0.i32(ptr nonnull align 16 %p, i8 0, i32 %zlen, i1 false)
  br label %done""",
        """alloc:
  %n32 = trunc i64 %tot to i32
  %p = call ptr @__blood_wasm_alloc(i32 %n32, i32 16)
  %null = icmp eq ptr %p, null
  br i1 %null, label %oom, label %zero
zero:
  %nz = icmp ne i32 %n32, 0
  br i1 %nz, label %fill, label %done
fill:
  call void @llvm.memset.p0.i32(ptr nonnull align 16 %p, i8 0, i32 %n32, i1 false)
  br label %done""",
    )

    memcmp_hdr = "define hidden i32 @memcmp(ptr nocapture readonly %a, ptr nocapture readonly %b, i32 %n) readonly #0 {"
    if ir.count(memcmp_hdr) != 1:
        raise ValueError(f"unexpected Venom WebAssembly ABI for {memcmp_hdr}")
    mstart = ir.index(memcmp_hdr)
    mend = ir.index("\n}", mstart) + 2
    ir = (
        ir[:mstart]
        + f"""{memcmp_hdr}
  %result = tail call i32 @pe_memcmp(ptr %a, ptr %b, i32 %n)
  ret i32 %result
}}"""
        + ir[mend:]
    )

    threads_ll = ROOT / "threads.ll"
    if not threads_ll.is_file():
        threads_ll = ROOT / "wasm_threads.ll"
    # The runtime declares only the intrinsics that it uses itself.
    count = "declare i64 @llvm.cttz.i64("
    if count not in ir:
        ir += f"\n{count}i64, i1 immarg) nounwind readnone\n"
    return ir + "\n" + threads_ll.read_text(encoding="utf-8")


def lock_per_thread(ir):
    # Venom's entry lock says that this instance is running Venom code. A second entry stops the
    # program for good. Every thread has an instance of its own, but they all share one memory.
    # As a plain global the lock would take a worker's call for a second entry of the main thread.
    row = "@__blood_wasm_latch = "
    if row not in ir:
        return ir
    ir, count = re.subn(rf"^({row}(?:external )?(?:hidden )?)(?:thread_local )?global i32\b",
                        r"\1thread_local global i32", ir, flags=re.M)
    if count != ir.count(row):
        raise ValueError("unexpected Venom WebAssembly ABI for the entry lock")
    return ir


def scoped_batches(ir):
    # Keep Venom in charge of slice addressing, checked bounds and invocation
    # of the typed closure. Reuse the compiler's original function for each
    # [i, i+1) range on a worker's private stack.
    pattern = r"^define [^\n]+\.pe_scoped_(dispatch|post|settle)_[a-f0-9]+\$[a-f0-9]+\([^\n]*\)[^\n]*\{\n.*?^\}"
    if not re.search(pattern, ir, re.M | re.S):
        return ir

    def wrap(match):
        fn = match.group(0)
        header = fn.splitlines()[0]
        if ("fastcc i8 @" not in header or "noinline" not in header
                or "dereferenceable(16) %arg_0" not in header
                or "dereferenceable(8) %arg_1" not in header
                or "i64 noundef %arg_2, i64 noundef %arg_3, i64 noundef %arg_4)" not in header
                or "call fastcc i8 %" not in fn):
            raise ValueError("unknown scoped batch layout")
        symbol = header.split("@", 1)[1].split("(", 1)[0]
        opening = header.split(" noinline")[0]
        if match.group(1) == "settle":
            return f"""{opening} noinline #0 {{
  %result = call i8 @pe_thread_settle()
  ret i8 %result
}}"""
        piece = symbol + "_part"
        body = fn.replace("@" + symbol + "(", "@" + piece + "(", 1)
        if match.group(1) == "post":
            return body + f"""

{opening} noinline #0 {{
  %result = call i8 @pe_thread_post(ptr @{piece}, ptr %arg_0, ptr %arg_1, i64 %arg_4, i64 %arg_3)
  ret i8 %result
}}"""
        return body + f"""

{opening} noinline #0 {{
  %task = alloca {{ptr, ptr, ptr, i64}}, align 8
  %slot = getelementptr {{ptr, ptr, ptr, i64}}, ptr %task, i32 0, i32 1
  %width = getelementptr {{ptr, ptr, ptr, i64}}, ptr %task, i32 0, i32 3
  %job = getelementptr {{ptr, ptr, ptr, i64}}, ptr %task, i32 0, i32 2
  store ptr @{piece}, ptr %task
  store ptr %arg_0, ptr %slot
  store ptr %arg_1, ptr %job
  store i64 %arg_4, ptr %width
  %descriptor = alloca {{ptr, ptr}}, align 4
  store ptr @pe_work_part, ptr %descriptor
  %capture = getelementptr ptr, ptr %descriptor, i32 1
  store ptr %task, ptr %capture
  %result = call i8 @pe_thread_dispatch(ptr %descriptor, i64 %arg_3)
  ret i8 %result
}}"""

    return re.sub(pattern, wrap, ir, flags=re.M | re.S) + """
define private fastcc i8 @pe_work_part(i64 %index, ptr %task) nounwind {
  %slot = getelementptr {ptr, ptr, ptr, i64}, ptr %task, i32 0, i32 1
  %width = getelementptr {ptr, ptr, ptr, i64}, ptr %task, i32 0, i32 3
  %job = getelementptr {ptr, ptr, ptr, i64}, ptr %task, i32 0, i32 2
  %code = load ptr, ptr %task
  %items = load ptr, ptr %slot
  %callback = load ptr, ptr %job
  %length = load i64, ptr %width
  %end = add nuw i64 %index, 1
  %result = call fastcc i8 %code(ptr %items, ptr %callback, i64 %index, i64 %end, i64 %length)
  ret i8 %result
}
declare hidden i8 @pe_thread_dispatch(ptr, i64)
declare hidden i8 @pe_thread_post(ptr, ptr, ptr, i64, i64)
declare hidden i8 @pe_thread_settle()
"""


# What `std.sync.SimPool` asks for threads. Everything else of it, such as handing out the pieces,
# is ordinary code above these two, which on wasm32 answer that there is one thread.
POOL = (
    ("std.rt.sim_pool_configured_threads", r"fastcc noundef i64 @[^(]+\(\)",
     "i64", "pe_pool_count()", "pe_pool_count()"),
    ("std.sync.SimPool.run_scoped", r"fastcc i8 @[^(]+\(i64 noundef %arg_0, ptr [^%]*dereferenceable\(8\) %arg_1\)",
     "i8", "pe_pool_run(ptr %arg_1, i64 %arg_0)", "pe_pool_run(ptr, i64)"),
)


def man_pool(ir):
    for name, shape, kind, call, declared in POOL:
        items = list(re.finditer(rf"^define [^\n]+\${re.escape(name)}\$[a-f0-9]+\([^\n]*\n.*?^\}}", ir, re.M | re.S))
        if not items:
            continue
        header = re.match(rf"define (?:hidden|internal) {shape}", items[0].group())
        if len(items) != 1 or not header:
            raise ValueError(f"unexpected Venom WebAssembly ABI for {name}")
        ir = ir[:items[0].start()] + f"""{header.group()} #0 {{
  %result = call {kind} @{call}
  ret {kind} %result
}}
declare hidden {kind} @{declared}
""" + ir[items[0].end():]
    return ir


def lower(ir):
    ir = ir.replace('"target-features"="+simd128', '"target-features"="+atomics,+simd128')
    ir = lock_per_thread(ir)
    if "define private noalias ptr @__blood_wasm_alloc(" in ir:
        for name, *_ in POOL:
            if f"${name}$" in ir:
                raise ValueError(f"{name} shares a unit with the heap and would stay on one thread")
        return lock_runtime(ir)
    ir = man_pool(scoped_batches(ir))
    for name, kind, args, call in (
        ("pe_scoped_tick_count", "i64", "", "pe_tick_count()"),
        ("pe_scoped_worker_count", "i64", "", "pe_thread_count()"),
    ):
        if f".{name}$" not in ir:
            continue
        pattern = rf"^define [^\n]+\.{name}\$[a-f0-9]+\([^\n]*\)[^\n]*\{{\n.*?^\}}"
        matches = list(re.finditer(pattern, ir, re.M | re.S))
        if not matches:
            continue
        if len(matches) != 1:
            raise ValueError(f"ambiguous scoped WebAssembly binding {name}")
        item = matches[0]
        definition = item.group().splitlines()[0]
        if "noinline" not in definition or f" {kind} @" not in definition:
            raise ValueError(f"unexpected signature for {name}")
        definition = definition.split(" noinline")[0]
        decl = call.split("(")[0]
        ir = ir[:item.start()] + f"""{definition} noinline #0 {{
  %result = call {kind} @{call}
  ret {kind} %result
}}
declare hidden {kind} @{decl}({args})
""" + ir[item.end():]
    return ir


def compile_clang(args):
    cc = os.environ["PE_THREAD_CC"]
    if "-c" not in args or "--" not in args or not args[-1].endswith(".ll"):
        become(cc, args)
    source = Path(args[-1])
    if os.name == "nt":
        # Venom puts hashed shards several folders below the staged checkout.
        # On Windows a normal temp root can put both the input and the
        # rewritten sibling beyond MAX_PATH, even when clang can open them.
        name = os.path.abspath(source)
        if len(name) >= 248 and not name.startswith(("\\\\?\\", "\\\\.\\")):
            source = Path("\\\\?\\UNC\\" + name[2:] if name.startswith("\\\\") else "\\\\?\\" + name)
    opts = ["-matomics", "-mbulk-memory", "-mmutable-globals", *args]
    original = source.read_text(encoding="utf-8")
    updated = lower(original)
    if updated == original:
        become(cc, opts)
    if os.name == "nt":
        # A temporary file that is open here cannot be read there by every program.
        number, name = tempfile.mkstemp(suffix=".ll", dir=source.parent)
        try:
            with open(number, "wb") as f:
                f.write(updated.encode())
            return subprocess.call([cc, *opts[:-1], name])
        finally:
            os.unlink(name)
    with tempfile.NamedTemporaryFile(suffix=".ll", dir=source.parent) as f:
        f.write(updated.encode())
        f.flush()
        return subprocess.call([cc, *opts[:-1], f.name])


def link(args):
    ld = os.environ["PE_THREAD_LD"]
    if "--no-entry" not in args:
        become(ld, args)
    # A linked game has a private --db under the temporary checkout.
    # Retain only LLVM's recomputable objects in the atomics object cache.
    # Keep Venom's toolchain partition, pruning policy and worker limits.
    cache = os.environ.get("BLOOD_CACHE_DIR")
    prefix = "--thinlto-cache-dir="
    if cache and os.environ.get("PE_LINK_GAME"):
        for i, arg in enumerate(args):
            if arg.startswith(prefix):
                backend = Path(arg[len(prefix):]).name
                if re.fullmatch("[0-9a-f]{16}", backend):
                    target = Path(cache) / "linked-thinlto" / backend
                    target.mkdir(parents=True, exist_ok=True)
                    args[i] = prefix + str(target)
    args = [a + ",+atomics" if a.startswith("--mllvm=-mattr=") else a for a in args]
    become(ld, [*args, "--shared-memory", "--max-memory=4294967296",
                "--import-memory", "--export=__stack_pointer",
                "--export=pe_thread_control", "--export=pe_thread_lane",
                "--export=pe_prepare_help", "--export=pe_prepare_stopped",
                "--export=pe_crew_help",
                "--export=__wasm_init_tls", "--export=__tls_base",
                "--export=__tls_size", "--export=__tls_align"])


if __name__ == "__main__":
    sys.exit(link(sys.argv[1:]) if "ld" in Path(sys.argv[0]).name else compile_clang(sys.argv[1:]))
