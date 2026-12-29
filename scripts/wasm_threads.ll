; The freestanding Venom runtime has one linear-memory heap. Keep its slow-path
; coalescing heap behind @pe_heap_gate, and front all small allocations
; (<= 8 KiB, align <= 16) with cache-line-aligned per-size-class bins using
; non-blocking trylocks (atomicrmw xchg acquire / store release).
;
; Hot small size classes (k = 0..127, block sizes 16..2048 B, usable 8..2040 B)
; are 4-way sharded by (@pe_lane & 3) in shard-major order (slot = (shard << 7) | k,
; slots 0..511) so peer shards for the same size class sit 8 KiB apart — zero false
; sharing on both 64-byte x86 and 128-byte ARM64/Apple Silicon cache lines — while
; misses steal non-blockingly from peer shards (supporting cross-thread
; producer/consumer flows such as sim -> render -> discard with zero TLS leaks).
; Medium classes (k = 128..512, block sizes 2064..8208 B, usable 2056..8200 B)
; use slots 512..896 (1 shard each).
;
; Total cached physical bytes across all 897 bins are bounded strictly below
; 16 MiB:
;   512 hot slots (16..2048 B)    * 16,384 B (16 KiB) = 8.00 MiB (64 KiB / class)
;   385 medium slots (2064..8208) * 16,416 B (~16 KiB)= 6.03 MiB
;   Worst-case total                                  = 14.03 MiB < 16 MiB.
;
; Header layout at %hdr = %p - 8 (shared with Venom's #11388 8B-header wasm32 runtime):
;   [%hdr + 0] = btag (sz | flags: bit0=USED, bit1=PREV_USED, bits2..3=0)
;                (neighbor PREV_USED updates are atomized by wasm_threads.py)
;   [%hdr + 4] = live magic (1110589772 when live; 0 when cached in bin or freed)
%PeBin = type { i32, ptr, i32, [52 x i8] }
@pe_heap_gate = private global i32 0, align 128
@pe_bin_total = private global i32 0, align 128
@pe_bins = private global [897 x %PeBin] zeroinitializer, align 128
@pe_cpu = private global [192 x i32] zeroinitializer, align 128
@pe_lane = private thread_local global i32 0, align 4
@pe_inside = private thread_local global i32 0, align 4
@pe_owned = private thread_local global ptr null, align 4
@pe_claimed = private thread_local global ptr null, align 4
@pe_helper_warm = private thread_local global i32 0, align 4
; Work beside the caller's own, see @pe_thread_post. One lane for drawing at 0 and
; one for the simulation at 16, each like those in @pe_cpu.
@pe_side = private global [32 x i32] zeroinitializer, align 128
; What a lane lends: {code, environment}, {range, items, job, width}, the slice, the closure.
%PeSidePost = type { { ptr, ptr }, { ptr, ptr, ptr, i64 }, [2 x i64], [2 x ptr] }
@pe_side_posts = private global [2 x %PeSidePost] zeroinitializer, align 16
@pe_side_owned = private thread_local global ptr null, align 4
; Posts inside of a post. They ran at once.
@pe_side_nested = private thread_local global i32 0, align 4
declare i32 @llvm.wasm.memory.atomic.wait32(ptr, i32, i64)
declare i32 @llvm.wasm.memory.atomic.notify(ptr, i32)
declare i32 @llvm.wasm.anytrue.v16i8(<16 x i8>) nounwind readnone

define private void @pe_acquire() nounwind {
entry:
  %fast = cmpxchg ptr @pe_heap_gate, i32 0, i32 1 acquire monotonic
  %got = extractvalue { i32, i1 } %fast, 1
  br i1 %got, label %done, label %spin
spin:
  %tries = phi i32 [ 0, %entry ], [ %ntries, %spin_next ]
  %cur = load atomic i32, ptr @pe_heap_gate monotonic, align 4
  %is_free = icmp eq i32 %cur, 0
  br i1 %is_free, label %retry_fast, label %spin_next
retry_fast:
  %r = cmpxchg ptr @pe_heap_gate, i32 0, i32 1 acquire monotonic
  %rgot = extractvalue { i32, i1 } %r, 1
  br i1 %rgot, label %done, label %spin_next
spin_next:
  %ntries = add nuw i32 %tries, 1
  %more = icmp ult i32 %ntries, 16
  br i1 %more, label %spin, label %slow
slow:
  %held = atomicrmw xchg ptr @pe_heap_gate, i32 2 acquire
  %free = icmp eq i32 %held, 0
  br i1 %free, label %done, label %park
park:
  %wait = call i32 @llvm.wasm.memory.atomic.wait32(ptr @pe_heap_gate, i32 2, i64 -1)
  br label %slow
done:
  ret void
}

define private void @pe_unlock() nounwind {
entry:
  %prev = atomicrmw xchg ptr @pe_heap_gate, i32 0 release
  %parked = icmp eq i32 %prev, 2
  br i1 %parked, label %wake, label %done
wake:
  %n = call i32 @llvm.wasm.memory.atomic.notify(ptr @pe_heap_gate, i32 1)
  br label %done
done:
  ret void
}

; Lock-free validation of a live binned heap pointer under the 8-byte header
; layout (%hdr = %p - 8). Neighbor PREV_USED updates on [%hdr + 0] are atomized
; by wasm_threads.py, so `load atomic i32 monotonic` is race-free; size bits
; and USED/flag bits are immutable while live. Returns tag = sz >> 4 (1..513)
; for binned blocks (usable = (tag << 4) - 8), or 0 otherwise.
define private i32 @pe_read_bin_tag(ptr %p) nounwind {
entry:
  %ua = ptrtoint ptr %p to i32
  %mis = and i32 %ua, 15
  %unaligned = icmp ne i32 %mis, 0
  %lt16 = icmp ult i32 %ua, 16
  %bad0 = or i1 %unaligned, %lt16
  br i1 %bad0, label %none, label %chk_bounds
chk_bounds:
  %hdr = sub i32 %ua, 8
  %hb = ptrtoint ptr @__heap_base to i32
  %before_heap = icmp ult i32 %hdr, %hb
  %pages = call i32 @llvm.wasm.memory.size.i32(i32 0)
  %page = lshr i32 %ua, 16
  %oob = icmp uge i32 %page, %pages
  %bad1 = or i1 %before_heap, %oob
  br i1 %bad1, label %none, label %chk_hdr
chk_hdr:
  %hp = inttoptr i32 %hdr to ptr
  %mp = getelementptr i8, ptr %hp, i32 4
  %mag = load i32, ptr %mp, align 4
  %ok_mag = icmp eq i32 %mag, 1110589772
  br i1 %ok_mag, label %chk_tag, label %none
chk_tag:
  %btag = load atomic i32, ptr %hp monotonic, align 4
  %fl = and i32 %btag, 13
  %ok_fl = icmp eq i32 %fl, 1
  %sz = and i32 %btag, -16
  %tag = lshr i32 %sz, 4
  %nz = icmp ne i32 %tag, 0
  %le513 = icmp ule i32 %tag, 513
  %ok0 = and i1 %ok_fl, %nz
  %ok1 = and i1 %ok0, %le513
  br i1 %ok1, label %good, label %none
good:
  ret i32 %tag
none:
  ret i32 0
}

define private ptr @pe_slot_take(i32 %slot, i32 %blk_sz) nounwind alwaysinline {
entry:
  %bin = getelementptr inbounds [897 x %PeBin], ptr @pe_bins, i32 0, i32 %slot
  br label %try_lock
try_lock:
  %try = phi i32 [ 0, %entry ], [ %ntry, %retry ]
  %was = atomicrmw xchg ptr %bin, i32 1 acquire, align 4
  %busy = icmp ne i32 %was, 0
  br i1 %busy, label %retry, label %locked
retry:
  %ntry = add nuw i32 %try, 1
  %again = icmp ult i32 %ntry, 4
  br i1 %again, label %try_lock, label %miss
locked:
  %head_p = getelementptr inbounds %PeBin, ptr %bin, i32 0, i32 1
  %p = load ptr, ptr %head_p, align 4
  %empty = icmp eq ptr %p, null
  br i1 %empty, label %unlock_miss, label %pop
pop:
  %next = load ptr, ptr %p, align 4
  store ptr %next, ptr %head_p, align 4
  %bytes_p = getelementptr inbounds %PeBin, ptr %bin, i32 0, i32 2
  %cur = load i32, ptr %bytes_p, align 4
  %rem = sub i32 %cur, %blk_sz
  store i32 %rem, ptr %bytes_p, align 4
  store atomic i32 0, ptr %bin release, align 4
  %tprev = atomicrmw sub ptr @pe_bin_total, i32 %blk_sz monotonic, align 4
  %mag_p = getelementptr i8, ptr %p, i32 -4
  store i32 1110589772, ptr %mag_p, align 4
  ret ptr %p
unlock_miss:
  store atomic i32 0, ptr %bin release, align 4
  br label %miss
miss:
  ret ptr null
}

define private i1 @pe_slot_put(i32 %slot, i32 %blk_sz, i32 %limit, ptr %p) nounwind alwaysinline {
entry:
  %tot = load atomic i32, ptr @pe_bin_total monotonic, align 4
  %tot_over = icmp uge i32 %tot, 12582912
  br i1 %tot_over, label %fallback, label %lock_init
lock_init:
  %bin = getelementptr inbounds [897 x %PeBin], ptr @pe_bins, i32 0, i32 %slot
  br label %try_lock
try_lock:
  %try = phi i32 [ 0, %lock_init ], [ %ntry, %retry ]
  %was = atomicrmw xchg ptr %bin, i32 1 acquire, align 4
  %busy = icmp ne i32 %was, 0
  br i1 %busy, label %retry, label %locked
retry:
  %ntry = add nuw i32 %try, 1
  %again = icmp ult i32 %ntry, 4
  br i1 %again, label %try_lock, label %fallback
locked:
  %bytes_p = getelementptr inbounds %PeBin, ptr %bin, i32 0, i32 2
  %cur = load i32, ptr %bytes_p, align 4
  %next_bytes = add nuw i32 %cur, %blk_sz
  %over = icmp ugt i32 %next_bytes, %limit
  br i1 %over, label %unlock_fallback, label %push
push:
  %mag_p = getelementptr i8, ptr %p, i32 -4
  store i32 0, ptr %mag_p, align 4
  %head_p = getelementptr inbounds %PeBin, ptr %bin, i32 0, i32 1
  %old = load ptr, ptr %head_p, align 4
  store ptr %old, ptr %p, align 4
  store ptr %p, ptr %head_p, align 4
  store i32 %next_bytes, ptr %bytes_p, align 4
  %tprev = atomicrmw add ptr @pe_bin_total, i32 %blk_sz monotonic, align 4
  store atomic i32 0, ptr %bin release, align 4
  ret i1 true
unlock_fallback:
  store atomic i32 0, ptr %bin release, align 4
  br label %fallback
fallback:
  ret i1 false
}

define private ptr @pe_alloc_slow(i32 %size, i32 %align) nounwind cold noinline {
entry:
  call void @pe_acquire()
  %res = call ptr @pe_unlocked___blood_wasm_alloc(i32 %size, i32 %align)
  call void @pe_unlock()
  ret ptr %res
}

define private void @pe_free_slow(ptr %p) nounwind cold noinline {
entry:
  call void @pe_acquire()
  call void @pe_unlocked___blood_wasm_free(ptr %p)
  call void @pe_unlock()
  ret void
}

define private ptr @pe_realloc_slow(ptr %p, i32 %bytes) nounwind cold noinline {
entry:
  call void @pe_acquire()
  %res = call ptr @pe_unlocked_realloc(ptr %p, i32 %bytes)
  call void @pe_unlock()
  ret ptr %res
}

define private ptr @pe_bin_steal(i32 %k, i32 %s0, i32 %blk_sz) nounwind cold noinline {
entry:
  br label %steal_loop
steal_loop:
  %step = phi i32 [ 1, %entry ], [ %nstep, %steal_next ]
  %sum = add nuw i32 %s0, %step
  %si = and i32 %sum, 3
  %si_off = shl nuw i32 %si, 7
  %sloti = or i32 %si_off, %k
  %pi = call ptr @pe_slot_take(i32 %sloti, i32 %blk_sz)
  %hiti = icmp ne ptr %pi, null
  br i1 %hiti, label %ret_pi, label %steal_next
ret_pi:
  ret ptr %pi
steal_next:
  %nstep = add nuw i32 %step, 1
  %more = icmp ult i32 %nstep, 4
  br i1 %more, label %steal_loop, label %miss
miss:
  ret ptr null
}

define private i1 @pe_bin_spill(i32 %k, i32 %s0, i32 %blk_sz, ptr %p) nounwind cold noinline {
entry:
  %s1p = add nuw i32 %s0, 1
  %s1 = and i32 %s1p, 3
  %s1_off = shl nuw i32 %s1, 7
  %slot1 = or i32 %s1_off, %k
  %ok1 = call i1 @pe_slot_put(i32 %slot1, i32 %blk_sz, i32 131072, ptr %p)
  ret i1 %ok1
}

define private ptr @pe_bin_take(i32 %k) nounwind {
entry:
  %k1 = add nuw i32 %k, 1
  %blk_sz = shl nuw i32 %k1, 4
  %hot = icmp ult i32 %k, 128
  br i1 %hot, label %hot_home, label %med
hot_home:
  %lane = load i32, ptr @pe_lane, align 4
  %s0 = and i32 %lane, 3
  %s0_off = shl nuw i32 %s0, 7
  %slot0 = or i32 %s0_off, %k
  %p0 = call ptr @pe_slot_take(i32 %slot0, i32 %blk_sz)
  %hit0 = icmp ne ptr %p0, null
  br i1 %hit0, label %ret_p0, label %steal
ret_p0:
  ret ptr %p0
steal:
  %ps = tail call ptr @pe_bin_steal(i32 %k, i32 %s0, i32 %blk_sz)
  ret ptr %ps
med:
  %mslot = add nuw i32 %k, 384
  %pm = call ptr @pe_slot_take(i32 %mslot, i32 %blk_sz)
  ret ptr %pm
}

define private i1 @pe_bin_put(i32 %k, ptr %p) nounwind {
entry:
  %k1 = add nuw i32 %k, 1
  %blk_sz = shl nuw i32 %k1, 4
  %hot = icmp ult i32 %k, 128
  br i1 %hot, label %hot_home, label %med
hot_home:
  %lane = load i32, ptr @pe_lane, align 4
  %s0 = and i32 %lane, 3
  %s0_off = shl nuw i32 %s0, 7
  %slot0 = or i32 %s0_off, %k
  %ok0 = call i1 @pe_slot_put(i32 %slot0, i32 %blk_sz, i32 131072, ptr %p)
  br i1 %ok0, label %yes, label %hot_spill
hot_spill:
  %ok1 = tail call i1 @pe_bin_spill(i32 %k, i32 %s0, i32 %blk_sz, ptr %p)
  ret i1 %ok1
med:
  %mslot = add nuw i32 %k, 384
  %okm = call i1 @pe_slot_put(i32 %mslot, i32 %blk_sz, i32 524288, ptr %p)
  ret i1 %okm
yes:
  ret i1 true
}

define private ptr @pe_alloc(i32 %size, i32 %align) nounwind {
entry:
  %al_nz = icmp ne i32 %align, 0
  %al_m1 = sub i32 %align, 1
  %al_and = and i32 %align, %al_m1
  %al_p2 = icmp eq i32 %al_and, 0
  %al_le16 = icmp ule i32 %align, 16
  %sz_le8k = icmp ule i32 %size, 8200
  %ok0 = and i1 %al_nz, %al_p2
  %ok1 = and i1 %al_le16, %sz_le8k
  %fast = and i1 %ok0, %ok1
  br i1 %fast, label %try_bin, label %slow
try_bin:
  %req = call i32 @llvm.umax.i32(i32 %size, i32 1)
  %p23 = add nuw i32 %req, 23
  %tag = lshr i32 %p23, 4
  %k = sub nuw i32 %tag, 1
  %hit = call ptr @pe_bin_take(i32 %k)
  %got = icmp ne ptr %hit, null
  br i1 %got, label %done, label %slow
done:
  ret ptr %hit
slow:
  %res = tail call ptr @pe_alloc_slow(i32 %size, i32 %align)
  ret ptr %res
}

define private void @pe_free(ptr %p) nounwind {
entry:
  %null = icmp eq ptr %p, null
  br i1 %null, label %done, label %try_bin
try_bin:
  %tag = call i32 @pe_read_bin_tag(ptr %p)
  %binned = icmp ne i32 %tag, 0
  br i1 %binned, label %put, label %slow
put:
  %k = sub nuw i32 %tag, 1
  %kept = call i1 @pe_bin_put(i32 %k, ptr %p)
  br i1 %kept, label %done, label %slow
slow:
  tail call void @pe_free_slow(ptr %p)
  ret void
done:
  ret void
}

define private ptr @pe_realloc(ptr %p, i32 %bytes) nounwind {
entry:
  %hi = icmp ugt i32 %bytes, 2147483647
  br i1 %hi, label %oom, label %chk_null
chk_null:
  %null = icmp eq ptr %p, null
  br i1 %null, label %fresh, label %chk_fast
fresh:
  %fp = tail call ptr @pe_alloc(i32 %bytes, i32 16)
  ret ptr %fp
chk_fast:
  %le8k = icmp ule i32 %bytes, 8200
  br i1 %le8k, label %chk_tag, label %slow
chk_tag:
  %tag = call i32 @pe_read_bin_tag(ptr %p)
  %binned = icmp ne i32 %tag, 0
  br i1 %binned, label %fast_realloc, label %slow
fast_realloc:
  %sz = shl nuw i32 %tag, 4
  %old_use = sub nuw i32 %sz, 8
  %bz = icmp eq i32 %bytes, 0
  br i1 %bz, label %move_blk, label %chk_fit
chk_fit:
  %le = icmp ule i32 %bytes, %old_use
  br i1 %le, label %chk_shrink, label %move_blk
chk_shrink:
  %sp23 = add nuw i32 %bytes, 23
  %sneed = and i32 %sp23, -16
  %srem = sub i32 %sz, %sneed
  %keep = icmp ult i32 %srem, 32
  br i1 %keep, label %in_place, label %shrink_move
in_place:
  ret ptr %p
shrink_move:
  %sp = call ptr @pe_alloc(i32 %bytes, i32 16)
  %snull = icmp eq ptr %sp, null
  br i1 %snull, label %in_place, label %do_shrink_cp
do_shrink_cp:
  call void @llvm.memcpy.p0.p0.i32(ptr nonnull align 16 %sp, ptr nonnull align 16 %p, i32 %bytes, i1 false)
  %sk = sub nuw i32 %tag, 1
  %skept = call i1 @pe_bin_put(i32 %sk, ptr %p)
  br i1 %skept, label %ret_sp, label %shrink_free_slow
shrink_free_slow:
  call void @pe_free_slow(ptr %p)
  br label %ret_sp
ret_sp:
  ret ptr %sp
move_blk:
  %np = call ptr @pe_alloc(i32 %bytes, i32 16)
  %nnull = icmp eq ptr %np, null
  br i1 %nnull, label %oom, label %do_cp_chk
do_cp_chk:
  %clen = call i32 @llvm.umin.i32(i32 %old_use, i32 %bytes)
  %has_c = icmp ne i32 %clen, 0
  br i1 %has_c, label %do_cp, label %rel_old
do_cp:
  call void @llvm.memcpy.p0.p0.i32(ptr nonnull align 16 %np, ptr nonnull align 16 %p, i32 %clen, i1 false)
  br label %rel_old
rel_old:
  %ok = sub nuw i32 %tag, 1
  %kept = call i1 @pe_bin_put(i32 %ok, ptr %p)
  br i1 %kept, label %ret_np, label %move_free_slow
move_free_slow:
  call void @pe_free_slow(ptr %p)
  br label %ret_np
ret_np:
  ret ptr %np
slow:
  %res = tail call ptr @pe_realloc_slow(ptr %p, i32 %bytes)
  ret ptr %res
oom:
  ret ptr null
}

; Vectorized 16-byte SIMD128 + 8-byte word-wide memcmp (with 4-byte overlapping
; pair for 4..7 bytes and byte loop for 0..3 bytes). WebAssembly is
; little-endian, so cttz(wa ^ wb) & ~7 gives the exact bit offset of the first
; differing unsigned byte in registers without reloading from memory.
define private i32 @pe_memcmp(ptr nocapture readonly %a, ptr nocapture readonly %b, i32 %n) nounwind readonly "no-builtins" {
entry:
  %ge16 = icmp uge i32 %n, 16
  br i1 %ge16, label %vec_init, label %chk8
vec_init:
  %last16 = sub nuw i32 %n, 16
  br label %vec_loop
vec_loop:
  %vi = phi i32 [ 0, %vec_init ], [ %vinext, %vec_step ]
  %vpa = getelementptr inbounds i8, ptr %a, i32 %vi
  %vpb = getelementptr inbounds i8, ptr %b, i32 %vi
  %va = load <16 x i8>, ptr %vpa, align 1
  %vb = load <16 x i8>, ptr %vpb, align 1
  %vdiff = xor <16 x i8> %va, %vb
  %vany = call i32 @llvm.wasm.anytrue.v16i8(<16 x i8> %vdiff)
  %vneq = icmp ne i32 %vany, 0
  br i1 %vneq, label %vec_diff, label %vec_eq
vec_eq:
  %vdone = icmp eq i32 %vi, %last16
  br i1 %vdone, label %ret_eq, label %vec_step
vec_step:
  %vadv = add nuw i32 %vi, 16
  %vinext = call i32 @llvm.umin.i32(i32 %vadv, i32 %last16)
  br label %vec_loop
vec_diff:
  %vd64 = bitcast <16 x i8> %vdiff to <2 x i64>
  %va64 = bitcast <16 x i8> %va to <2 x i64>
  %vb64 = bitcast <16 x i8> %vb to <2 x i64>
  %vx0 = extractelement <2 x i64> %vd64, i32 0
  %vx1 = extractelement <2 x i64> %vd64, i32 1
  %vlo = icmp ne i64 %vx0, 0
  %va0 = extractelement <2 x i64> %va64, i32 0
  %va1 = extractelement <2 x i64> %va64, i32 1
  %vb0 = extractelement <2 x i64> %vb64, i32 0
  %vb1 = extractelement <2 x i64> %vb64, i32 1
  %vsa = select i1 %vlo, i64 %va0, i64 %va1
  %vsb = select i1 %vlo, i64 %vb0, i64 %vb1
  %vsx = select i1 %vlo, i64 %vx0, i64 %vx1
  br label %extract_diff
chk8:
  %ge8 = icmp uge i32 %n, 8
  br i1 %ge8, label %word_head, label %chk4
word_head:
  %wa0 = load i64, ptr %a, align 1
  %wb0 = load i64, ptr %b, align 1
  %wx0 = xor i64 %wa0, %wb0
  %wn0 = icmp ne i64 %wx0, 0
  br i1 %wn0, label %extract_diff, label %word_chk_tail
word_chk_tail:
  %eq8 = icmp eq i32 %n, 8
  br i1 %eq8, label %ret_eq, label %word_tail
word_tail:
  %t8 = sub nuw i32 %n, 8
  %ta8 = getelementptr inbounds i8, ptr %a, i32 %t8
  %tb8 = getelementptr inbounds i8, ptr %b, i32 %t8
  %wa1 = load i64, ptr %ta8, align 1
  %wb1 = load i64, ptr %tb8, align 1
  %wx1 = xor i64 %wa1, %wb1
  %wn1 = icmp ne i64 %wx1, 0
  br i1 %wn1, label %extract_diff, label %ret_eq
chk4:
  %ge4 = icmp uge i32 %n, 4
  br i1 %ge4, label %dword_head, label %small_loop
dword_head:
  %da0 = load i32, ptr %a, align 1
  %db0 = load i32, ptr %b, align 1
  %dx0 = xor i32 %da0, %db0
  %dn0 = icmp ne i32 %dx0, 0
  br i1 %dn0, label %dword_diff0, label %dword_chk_tail
dword_diff0:
  %dxa0 = zext i32 %da0 to i64
  %dxb0 = zext i32 %db0 to i64
  %dxx0 = zext i32 %dx0 to i64
  br label %extract_diff
dword_chk_tail:
  %eq4 = icmp eq i32 %n, 4
  br i1 %eq4, label %ret_eq, label %dword_tail
dword_tail:
  %t4 = sub nuw i32 %n, 4
  %ta = getelementptr inbounds i8, ptr %a, i32 %t4
  %tb = getelementptr inbounds i8, ptr %b, i32 %t4
  %da1 = load i32, ptr %ta, align 1
  %db1 = load i32, ptr %tb, align 1
  %dx1 = xor i32 %da1, %db1
  %dn1 = icmp ne i32 %dx1, 0
  br i1 %dn1, label %dword_diff1, label %ret_eq
dword_diff1:
  %dxa1 = zext i32 %da1 to i64
  %dxb1 = zext i32 %db1 to i64
  %dxx1 = zext i32 %dx1 to i64
  br label %extract_diff
extract_diff:
  %ea = phi i64 [ %vsa, %vec_diff ], [ %wa0, %word_head ], [ %wa1, %word_tail ], [ %dxa0, %dword_diff0 ], [ %dxa1, %dword_diff1 ]
  %eb = phi i64 [ %vsb, %vec_diff ], [ %wb0, %word_head ], [ %wb1, %word_tail ], [ %dxb0, %dword_diff0 ], [ %dxb1, %dword_diff1 ]
  %ex = phi i64 [ %vsx, %vec_diff ], [ %wx0, %word_head ], [ %wx1, %word_tail ], [ %dxx0, %dword_diff0 ], [ %dxx1, %dword_diff1 ]
  %tz = call i64 @llvm.cttz.i64(i64 %ex, i1 true)
  %sh = and i64 %tz, -8
  %sa = lshr i64 %ea, %sh
  %sb = lshr i64 %eb, %sh
  %ba = and i64 %sa, 255
  %bb = and i64 %sb, 255
  %ia = trunc i64 %ba to i32
  %ib = trunc i64 %bb to i32
  %res = sub nsw i32 %ia, %ib
  ret i32 %res
small_loop:
  %si = phi i32 [ 0, %chk4 ], [ %snext, %small_same ]
  %sdone = icmp eq i32 %si, %n
  br i1 %sdone, label %ret_eq, label %small_cmp
small_cmp:
  %spa = getelementptr inbounds i8, ptr %a, i32 %si
  %spb = getelementptr inbounds i8, ptr %b, i32 %si
  %sva = load i8, ptr %spa, align 1
  %svb = load i8, ptr %spb, align 1
  %seq = icmp eq i8 %sva, %svb
  br i1 %seq, label %small_same, label %small_diff
small_same:
  %snext = add nuw i32 %si, 1
  br label %small_loop
small_diff:
  %sza = zext i8 %sva to i32
  %szb = zext i8 %svb to i32
  %sd = sub nsw i32 %sza, %szb
  ret i32 %sd
ret_eq:
  ret i32 0
}

define ptr @pe_thread_control() "wasm-export-name"="pe_thread_control" {
  ret ptr @pe_cpu
}

define void @pe_thread_lane(i32 %role) "wasm-export-name"="pe_thread_lane" {
  store i32 %role, ptr @pe_lane
  ret void
}

; 0 = wake counter, 1 = active helpers, 2 = shutdown. 4/5 count real draws
; and tick batches completed by dedicated helpers. 16 and 32 start the two
; job lanes. Each holds a gate, next index, job count, closure and trap flag.
define hidden i64 @pe_thread_count() nounwind {
  %role = load i32, ptr @pe_lane
  %owner = icmp ult i32 %role, 2
  %inside = load i32, ptr @pe_inside
  %outside = icmp eq i32 %inside, 0
  %allowed = and i1 %owner, %outside
  %workers = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 1) acquire, align 4
  %helpers = select i1 %allowed, i32 %workers, i32 0
  %total = add i32 %helpers, 1
  %n = zext i32 %total to i64
  ret i64 %n
}

define hidden i64 @pe_tick_count() nounwind {
  %role = load i32, ptr @pe_lane
  %tick = icmp eq i32 %role, 1
  %n = call i64 @pe_thread_count()
  %workers = select i1 %tick, i64 %n, i64 1
  ret i64 %workers
}

; The job descriptor is a Venom scoped closure {code, environment}. Job
; indices are claimed exactly once. No reference escapes the join below.
define private void @pe_drain(ptr %base, i1 %helper) nounwind {
entry:
  %next = getelementptr i32, ptr %base, i32 1
  %limit = getelementptr i32, ptr %base, i32 2
  %count = load i32, ptr %limit
  %slot = getelementptr i32, ptr %base, i32 3
  %descriptor = load ptr, ptr %slot
  %code = load ptr, ptr %descriptor
  %capture = getelementptr ptr, ptr %descriptor, i32 1
  %env = load ptr, ptr %capture
  %tick = icmp eq ptr %base, getelementptr (i32, ptr @pe_cpu, i32 32)
  %yielding = and i1 %tick, %helper
  %metric = select i1 %tick, ptr getelementptr (i32, ptr @pe_cpu, i32 5), ptr getelementptr (i32, ptr @pe_cpu, i32 4)
  br label %check
check:
  br i1 %yielding, label %priority, label %claim
priority:
  %drawing = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 16) acquire, align 4
  %free = icmp eq i32 %drawing, 0
  br i1 %free, label %claim, label %done
claim:
  %idx = atomicrmw add ptr %next, i32 1 monotonic
  %valid = icmp ult i32 %idx, %count
  br i1 %valid, label %call, label %done
call:
  %i = zext i32 %idx to i64
  %ignored = call fastcc i8 %code(i64 %i, ptr %env)
  br i1 %helper, label %record, label %check
record:
  %served = atomicrmw add ptr %metric, i32 1 monotonic
  br label %check
done:
  ret void
}

; Bit zero opens a lane. The other bits count joined workers. Closing the
; gate and joining are one atomic operation, so a late helper cannot borrow
; the caller's stack after the join completed.
define hidden i8 @pe_thread_dispatch(ptr %descriptor, i64 %jobs) nounwind {
entry:
  %initial = load i32, ptr @pe_inside
  %available = call i64 @pe_thread_count()
  %enabled = icmp ugt i64 %available, 1
  %wide = icmp ugt i64 %jobs, 1
  %use = and i1 %enabled, %wide
  store i32 1, ptr @pe_inside
  br i1 %use, label %publish, label %serial
serial:
  %code = load ptr, ptr %descriptor
  %capture = getelementptr ptr, ptr %descriptor, i32 1
  %env = load ptr, ptr %capture
  br label %again
again:
  %i = phi i64 [0, %serial], [%after, %run]
  %more = icmp ult i64 %i, %jobs
  br i1 %more, label %run, label %done
run:
  %ignored = call fastcc i8 %code(i64 %i, ptr %env)
  %after = add i64 %i, 1
  br label %again
publish:
  %role = load i32, ptr @pe_lane
  %tick = icmp eq i32 %role, 1
  %base = select i1 %tick, ptr getelementptr (i32, ptr @pe_cpu, i32 32), ptr getelementptr (i32, ptr @pe_cpu, i32 16)
  %next = getelementptr i32, ptr %base, i32 1
  %limit = getelementptr i32, ptr %base, i32 2
  %slot = getelementptr i32, ptr %base, i32 3
  %fault = getelementptr i32, ptr %base, i32 4
  %count = trunc i64 %jobs to i32
  store atomic i32 0, ptr %next monotonic, align 4
  store i32 %count, ptr %limit
  store ptr %descriptor, ptr %slot
  store atomic i32 0, ptr %fault monotonic, align 4
  store ptr %base, ptr @pe_owned
  store atomic i32 1, ptr %base release, align 4
  %pulse = atomicrmw add ptr @pe_cpu, i32 1 release
  %woke = call i32 @llvm.wasm.memory.atomic.notify(ptr @pe_cpu, i32 16)
  call void @pe_drain(ptr %base, i1 false)
  call void @pe_finish(ptr %base)
  store ptr null, ptr @pe_owned
  br label %done
done:
  store i32 %initial, ptr @pe_inside
  ret i8 0
}

; Closes a lane, waits for its helpers and passes on a fault of theirs.
define private void @pe_finish(ptr %base) nounwind {
entry:
  %slot = getelementptr i32, ptr %base, i32 3
  %fault = getelementptr i32, ptr %base, i32 4
  %was = atomicrmw and ptr %base, i32 -2 acq_rel
  br label %join
join:
  %spins = phi i32 [0, %entry], [%next_spins, %spin], [0, %wait]
  %remaining = load atomic i32, ptr %base acquire, align 4
  %released = icmp eq i32 %remaining, 0
  br i1 %released, label %joined, label %check_spin
check_spin:
  %keep_spinning = icmp ult i32 %spins, 4096
  br i1 %keep_spinning, label %spin, label %wait
spin:
  %next_spins = add i32 %spins, 1
  br label %join
wait:
  %slept = call i32 @llvm.wasm.memory.atomic.wait32(ptr %base, i32 %remaining, i64 -1)
  br label %join
joined:
  store ptr null, ptr %slot
  %failed = load atomic i32, ptr %fault acquire, align 4
  %ok = icmp eq i32 %failed, 0
  br i1 %ok, label %done, label %bad
bad:
  call void @llvm.trap()
  unreachable
done:
  ret void
}

; Lends jobs to idle helpers and returns, so that the caller can go on with work that has
; nothing to do with them. The caller keeps its own lane for that. What it lent stays
; borrowed until @pe_thread_settle, so the slice and the closure are copied here: the
; caller's stack may have reused their places by then.
define hidden i8 @pe_thread_post(ptr %piece, ptr %items, ptr %job, i64 %width, i64 %jobs) nounwind {
entry:
  %role = load i32, ptr @pe_lane
  %tick = icmp eq i32 %role, 1
  %lane = zext i1 %tick to i32
  %open = load ptr, ptr @pe_side_owned
  %nested = icmp ne ptr %open, null
  br i1 %nested, label %serial, label %publish
serial:
  %depth = load i32, ptr @pe_side_nested
  %deeper = add i32 %depth, 1
  store i32 %deeper, ptr @pe_side_nested
  %all = call fastcc i8 %piece(ptr %items, ptr %job, i64 0, i64 %jobs, i64 %width)
  ret i8 0
publish:
  %post = getelementptr [2 x %PeSidePost], ptr @pe_side_posts, i32 0, i32 %lane
  %task = getelementptr %PeSidePost, ptr %post, i32 0, i32 1
  %own_items = getelementptr %PeSidePost, ptr %post, i32 0, i32 2
  %own_job = getelementptr %PeSidePost, ptr %post, i32 0, i32 3
  %slice = load [2 x i64], ptr %items, align 4
  store [2 x i64] %slice, ptr %own_items, align 8
  %closure = load [2 x ptr], ptr %job, align 4
  store [2 x ptr] %closure, ptr %own_job, align 8
  store ptr %piece, ptr %task, align 8
  %items_at = getelementptr { ptr, ptr, ptr, i64 }, ptr %task, i32 0, i32 1
  store ptr %own_items, ptr %items_at, align 4
  %job_at = getelementptr { ptr, ptr, ptr, i64 }, ptr %task, i32 0, i32 2
  store ptr %own_job, ptr %job_at, align 8
  %width_at = getelementptr { ptr, ptr, ptr, i64 }, ptr %task, i32 0, i32 3
  store i64 %width, ptr %width_at, align 8
  store ptr @pe_side_part, ptr %post, align 8
  %env_at = getelementptr { ptr, ptr }, ptr %post, i32 0, i32 1
  store ptr %task, ptr %env_at, align 4
  %at = shl i32 %lane, 4
  %base = getelementptr i32, ptr @pe_side, i32 %at
  %next = getelementptr i32, ptr %base, i32 1
  %limit = getelementptr i32, ptr %base, i32 2
  %slot = getelementptr i32, ptr %base, i32 3
  %fault = getelementptr i32, ptr %base, i32 4
  %count = trunc i64 %jobs to i32
  store atomic i32 0, ptr %next monotonic, align 4
  store atomic i32 %count, ptr %limit monotonic, align 4
  store ptr %post, ptr %slot
  store atomic i32 0, ptr %fault monotonic, align 4
  store ptr %base, ptr @pe_side_owned
  store atomic i32 1, ptr %base release, align 4
  %pulse = atomicrmw add ptr @pe_cpu, i32 1 release
  %woke = call i32 @llvm.wasm.memory.atomic.notify(ptr @pe_cpu, i32 16)
  ret i8 0
}

define private fastcc i8 @pe_side_part(i64 %index, ptr %task) nounwind {
  %items_at = getelementptr { ptr, ptr, ptr, i64 }, ptr %task, i32 0, i32 1
  %job_at = getelementptr { ptr, ptr, ptr, i64 }, ptr %task, i32 0, i32 2
  %width_at = getelementptr { ptr, ptr, ptr, i64 }, ptr %task, i32 0, i32 3
  %code = load ptr, ptr %task
  %items = load ptr, ptr %items_at
  %job = load ptr, ptr %job_at
  %width = load i64, ptr %width_at
  %end = add nuw i64 %index, 1
  %result = call fastcc i8 %code(ptr %items, ptr %job, i64 %index, i64 %end, i64 %width)
  ret i8 %result
}

; Does what no helper has begun and waits for the rest.
define hidden i8 @pe_thread_settle() nounwind {
entry:
  %depth = load i32, ptr @pe_side_nested
  %inner = icmp ne i32 %depth, 0
  br i1 %inner, label %up, label %outer
up:
  %less = sub i32 %depth, 1
  store i32 %less, ptr @pe_side_nested
  ret i8 0
outer:
  %base = load ptr, ptr @pe_side_owned
  call void @pe_drain(ptr %base, i1 false)
  call void @pe_finish(ptr %base)
  store ptr null, ptr @pe_side_owned
  ret i8 0
}

; A side lane stays open while its owner works on something else. A helper that finds
; nothing left in it has to look elsewhere.
define private i32 @pe_side_join(ptr %base) nounwind {
entry:
  %state = load atomic i32, ptr %base acquire, align 4
  %open = trunc i32 %state to i1
  br i1 %open, label %look, label %no
look:
  %next_at = getelementptr i32, ptr %base, i32 1
  %limit_at = getelementptr i32, ptr %base, i32 2
  %next = load atomic i32, ptr %next_at monotonic, align 4
  %limit = load atomic i32, ptr %limit_at monotonic, align 4
  %left = icmp ult i32 %next, %limit
  br i1 %left, label %join, label %no
join:
  %some = call i32 @pe_join(ptr %base)
  ret i32 %some
no:
  ret i32 0
}

define private void @pe_leave(ptr %base) nounwind {
entry:
  store ptr null, ptr @pe_claimed
  %prev = atomicrmw sub ptr %base, i32 2 acq_rel
  %last = icmp eq i32 %prev, 2
  br i1 %last, label %wake, label %done
wake:
  %n = call i32 @llvm.wasm.memory.atomic.notify(ptr %base, i32 1)
  br label %done
done:
  ret void
}

define private i32 @pe_join(ptr %base) nounwind {
entry:
  %state = load atomic i32, ptr %base acquire, align 4
  %open = trunc i32 %state to i1
  br i1 %open, label %join, label %no
join:
  %joined = add i32 %state, 2
  %pair = cmpxchg ptr %base, i32 %state, i32 %joined acq_rel acquire
  %yes = extractvalue { i32, i1 } %pair, 1
  br i1 %yes, label %work, label %retry
work:
  store ptr %base, ptr @pe_claimed
  call void @pe_drain(ptr %base, i1 true)
  call void @pe_leave(ptr %base)
  br label %retry
no:
  ret i32 0
retry:
  ret i32 1
}

define i32 @pe_prepare_help() "wasm-export-name"="pe_prepare_help" {
entry:
  br label %try_lanes
try_lanes:
  %beside = call i32 @pe_side_join(ptr @pe_side)
  %none = icmp eq i32 %beside, 0
  br i1 %none, label %lanes, label %yes
lanes:
  %draw = call i32 @pe_join(ptr getelementptr (i32, ptr @pe_cpu, i32 16))
  %idle = icmp eq i32 %draw, 0
  br i1 %idle, label %spare, label %yes
spare:
  %tick_beside = call i32 @pe_side_join(ptr getelementptr (i32, ptr @pe_side, i32 16))
  %unasked = icmp eq i32 %tick_beside, 0
  br i1 %unasked, label %last, label %yes
last:
  %tick = call i32 @pe_join(ptr getelementptr (i32, ptr @pe_cpu, i32 32))
  %did_tick = icmp ne i32 %tick, 0
  br i1 %did_tick, label %yes, label %check_warm
check_warm:
  %warm = load i32, ptr @pe_helper_warm, align 4
  %is_warm = icmp ne i32 %warm, 0
  br i1 %is_warm, label %warm_start, label %sleep
warm_start:
  store i32 0, ptr @pe_helper_warm, align 4
  br label %warm_poll
warm_poll:
  %iter = phi i32 [ 0, %warm_start ], [ %niter, %warm_next ]
  %stop = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 2) monotonic, align 4
  %stopping = icmp ne i32 %stop, 0
  br i1 %stopping, label %sleep, label %warm_check
warm_check:
  %w0 = load atomic i32, ptr @pe_side monotonic, align 4
  %w1 = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 16) monotonic, align 4
  %w2 = load atomic i32, ptr getelementptr (i32, ptr @pe_side, i32 16) monotonic, align 4
  %w3 = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 32) monotonic, align 4
  %o01 = or i32 %w0, %w1
  %o23 = or i32 %w2, %w3
  %oall = or i32 %o01, %o23
  %any_open = and i32 %oall, 1
  %has_work = icmp ne i32 %any_open, 0
  br i1 %has_work, label %try_lanes, label %warm_next
warm_next:
  %niter = add nuw i32 %iter, 1
  %keep = icmp ult i32 %niter, 32768
  br i1 %keep, label %warm_poll, label %sleep
yes:
  store i32 1, ptr @pe_helper_warm, align 4
  ret i32 1
sleep:
  ret i32 0
}

; Takes a lane back from the helpers after its owner failed.
define private void @pe_withdraw(ptr %posted) nounwind {
entry:
  %borrowed = icmp ne ptr %posted, null
  br i1 %borrowed, label %close, label %done
close:
  %before = atomicrmw and ptr %posted, i32 -2 acq_rel
  br label %join
join:
  %left = load atomic i32, ptr %posted acquire, align 4
  %released = icmp eq i32 %left, 0
  br i1 %released, label %joined, label %wait
wait:
  %slept = call i32 @llvm.wasm.memory.atomic.wait32(ptr %posted, i32 %left, i64 -1)
  br label %join
joined:
  %job = getelementptr i32, ptr %posted, i32 3
  store ptr null, ptr %job
  br label %done
done:
  ret void
}

; Only called in the failing worker, after its callback stack has unwound.
define void @pe_prepare_stopped() "wasm-export-name"="pe_prepare_stopped" {
entry:
  %posted = load ptr, ptr @pe_owned
  call void @pe_withdraw(ptr %posted)
  %beside = load ptr, ptr @pe_side_owned
  call void @pe_withdraw(ptr %beside)
  store ptr null, ptr @pe_owned
  store ptr null, ptr @pe_side_owned
  store i32 0, ptr @pe_side_nested
  store i32 0, ptr @pe_inside
  %base = load ptr, ptr @pe_claimed
  %holding = icmp ne ptr %base, null
  br i1 %holding, label %fault, label %done
fault:
  %slot = getelementptr i32, ptr %base, i32 4
  store atomic i32 1, ptr %slot release, align 4
  call void @pe_leave(ptr %base)
  br label %done
done:
  ret void
}
