; The freestanding Venom runtime has one linear-memory heap, which joins free neighbours.
; Only one thread at a time can use it: @pe_heap_gate. Everything below is there so that
; few calls need it. A block takes one of three ways:
;
;   1. The thread's own cache, @pe_cache, for requests up to 8 KiB. No atomics. Each size
;      class has a list in use and a spare list, which is either full or empty. A full list
;      is a batch: 32 blocks up to 496 bytes, and half as many for every doubling above
;      that, so 8 to 16 KiB from 256 bytes on.
;   2. The shelves, @pe_shelves, which all threads share. A thread with two full lists puts
;      one there and a thread with none takes one, each with one compare-and-swap however
;      many blocks it holds. So blocks that one thread allocates and another frees go round
;      without the heap.
;   3. The heap. When a shelf is empty, one turn at the gate brings up to a batch, and what is
;      too much on the shelves goes back one batch per turn.
;
; Requests above 8 KiB and up to 64 KiB have no cache in the thread. They look on the shelf,
; where a batch is one block for them, and then in the heap. A freed one goes to the shelf
; while that has fewer than 4 of its class or the heap is busy, and otherwise to the heap, so
; that it is joined and lists can grow where they lie. Everything larger always goes to the
; heap.
;
; Size classes are the bins of the heap: steps of 16 bytes up to 512 and 16 steps for every
; doubling above. So a block is at most 1/16 larger than needed. A freed block goes to the
; class at or below its size.
;
; Shelves need no lock. The top of one is a single i64, and a thread that is interrupted in
; the middle keeps nobody waiting:
;   bits 0..27   address of the first block of the top batch, divided by 16
;   bits 28..39  number of batches
;   bits 40..63  changes with every batch put there, so a swap that is late fails
; A free block holds the next one in its first word. The first block of a batch on a shelf
; holds the next batch in its second word. The smallest block has 8 usable bytes.
;
; Memory that is free but not in the heap:
;   shelves       at most 32 MiB in all, counted at the size of the classes (a block can be up
;                 to 1/16 larger), and while a thread puts a batch there, that one more.
;                 Above it the class that holds the most gives a batch back. So what a
;                 finished phase left behind makes room for the present one.
;   per thread    at most 2 batches of each of 97 classes, 2.0 MiB together, however long the
;                 thread is idle.
; @pe_prepare_stopped returns what the calling thread has cached. A thread that is ended from
; outside takes its cache with it: at most those 2.0 MiB stay unused, and nobody waits for
; them. An allocation that finds no memory empties the shelves and tries again.
;
; Header layout at %hdr = %p - 8 (shared with Venom's #11388 8B-header wasm32 runtime):
;   [%hdr + 0] = btag (sz | flags: bit0=USED, bit1=PREV_USED, bits2..3=0)
;                (neighbor PREV_USED updates are atomized by wasm_threads.py)
;   [%hdr + 4] = live magic (1110589772 when live; 0 when cached, on a shelf or freed)
; For the heap a cached block is in use, so it is never joined with a neighbour.
%PeCache = type { ptr, i32, ptr, i32 } ; list in use, room left in it, spare list, unused
@pe_heap_gate = private global i32 0, align 128
@pe_shelves = private global [146 x [16 x i64]] zeroinitializer, align 128
@pe_shelf_bytes = private global i32 0, align 128
@pe_cache = private thread_local global [98 x %PeCache] zeroinitializer, align 16
@pe_cpu = private global [224 x i32] zeroinitializer, align 128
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

; A turn in the heap takes up to about a microsecond, and parking a thread takes longer. So a
; thread looks for about as long before it parks.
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
  %more = icmp ult i32 %ntries, 400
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

; True when nobody is in the heap. Never waits.
define private i1 @pe_try_acquire() nounwind {
  %pair = cmpxchg ptr @pe_heap_gate, i32 0, i32 1 acquire monotonic
  %got = extractvalue { i32, i1 } %pair, 1
  ret i1 %got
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

; The class at or below a block of %bytes: bytes / 16 up to 511, then 16 classes for every
; doubling. The same number as @__blood_wasm_bin.
define private i32 @pe_class(i32 %bytes) nounwind readnone alwaysinline {
  %wide = or i32 %bytes, 256
  %zeros = call i32 @llvm.ctlz.i32(i32 %wide, i1 true)
  %shift = sub nuw i32 27, %zeros
  %step = lshr i32 %bytes, %shift
  %octave = sub nuw i32 23, %zeros
  %base = shl nuw i32 %octave, 4
  %k = add nuw i32 %base, %step
  ret i32 %k
}

; Bytes of a block of class %k, its header included.
define private i32 @pe_class_bytes(i32 %k) nounwind readnone {
  %octave = lshr i32 %k, 4
  %low = and i32 %k, 15
  %steps = or i32 %low, 16
  %shift = add nuw i32 %octave, 3
  %big = shl nuw i32 %steps, %shift
  %small = shl nuw i32 %k, 4
  %is_small = icmp ult i32 %k, 16
  %bytes = select i1 %is_small, i32 %small, i32 %big
  ret i32 %bytes
}

; Blocks in a batch of class %k: 32 up to 496 bytes, then half for every doubling, at least 1.
define private i32 @pe_batch_blocks(i32 %k) nounwind readnone {
  %octave = lshr i32 %k, 4
  %first = call i32 @llvm.umax.i32(i32 %octave, i32 1)
  %halvings = sub nuw i32 %first, 1
  %blocks = lshr i32 32, %halvings
  %some = call i32 @llvm.umax.i32(i32 %blocks, i32 1)
  ret i32 %some
}

define private i32 @pe_batch_bytes(i32 %k) nounwind readnone {
  %blocks = call i32 @pe_batch_blocks(i32 %k)
  %each = call i32 @pe_class_bytes(i32 %k)
  %bytes = mul nuw i32 %blocks, %each
  ret i32 %bytes
}

; Lock-free validation of a live heap pointer under the 8-byte header layout
; (%hdr = %p - 8). Neighbor PREV_USED updates on [%hdr + 0] are atomized by
; wasm_threads.py, so `load atomic i32 monotonic` is race-free; size bits and
; USED/flag bits are immutable while live. Returns the bytes of the block with its
; header, or 0 for anything that is not a live block. The heap decides about those.
define private i32 @pe_block_bytes(ptr %p) nounwind {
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
  %bytes = select i1 %ok_fl, i32 %sz, i32 0
  ret i32 %bytes
none:
  ret i32 0
}

; Puts a batch on the shelf of class %k. False when the count of the shelf is full.
define private i1 @pe_shelf_put(i32 %k, ptr %batch) nounwind noinline {
entry:
  %shelf = getelementptr inbounds [146 x [16 x i64]], ptr @pe_shelves, i32 0, i32 %k
  %below_p = getelementptr inbounds i8, ptr %batch, i32 4
  %addr = ptrtoint ptr %batch to i32
  %unit = lshr exact i32 %addr, 4
  %unit64 = zext i32 %unit to i64
  %first = load atomic i64, ptr %shelf monotonic, align 8
  br label %try
try:
  %top = phi i64 [ %first, %entry ], [ %seen, %link ]
  %count = and i64 %top, 1099243192320
  %full = icmp eq i64 %count, 1099243192320
  br i1 %full, label %no, label %link
link:
  %top32 = trunc i64 %top to i32
  %below = shl i32 %top32, 4
  store atomic i32 %below, ptr %below_p monotonic, align 4
  %rest = and i64 %top, -268435456
  %more = add i64 %rest, 1099780063232
  %new = or i64 %more, %unit64
  %swap = cmpxchg ptr %shelf, i64 %top, i64 %new release monotonic, align 8
  %seen = extractvalue { i64, i1 } %swap, 0
  %ok = extractvalue { i64, i1 } %swap, 1
  br i1 %ok, label %yes, label %try
yes:
  %bytes = call i32 @pe_batch_bytes(i32 %k)
  %was = atomicrmw add ptr @pe_shelf_bytes, i32 %bytes monotonic
  ret i1 true
no:
  ret i1 false
}

; Takes a batch from the shelf of class %k, or null. Another thread may take the same batch
; first and write to it, so %below can be anything. Then the swap fails.
define private ptr @pe_shelf_take(i32 %k) nounwind noinline {
entry:
  %shelf = getelementptr inbounds [146 x [16 x i64]], ptr @pe_shelves, i32 0, i32 %k
  %first = load atomic i64, ptr %shelf acquire, align 8
  br label %try
try:
  %top = phi i64 [ %first, %entry ], [ %seen, %swap_it ]
  %top32 = trunc i64 %top to i32
  %addr = shl i32 %top32, 4
  %batch = inttoptr i32 %addr to ptr
  %empty = icmp eq i32 %addr, 0
  br i1 %empty, label %none, label %swap_it
swap_it:
  %below_p = getelementptr inbounds i8, ptr %batch, i32 4
  %below = load atomic i32, ptr %below_p monotonic, align 4
  %unit = lshr i32 %below, 4
  %unit64 = zext i32 %unit to i64
  %rest = and i64 %top, -268435456
  %less = sub i64 %rest, 268435456
  %new = or i64 %less, %unit64
  %swap = cmpxchg ptr %shelf, i64 %top, i64 %new acquire acquire, align 8
  %seen = extractvalue { i64, i1 } %swap, 0
  %ok = extractvalue { i64, i1 } %swap, 1
  br i1 %ok, label %got, label %try
got:
  %bytes = call i32 @pe_batch_bytes(i32 %k)
  %was = atomicrmw sub ptr @pe_shelf_bytes, i32 %bytes monotonic
  ret ptr %batch
none:
  ret ptr null
}

; Gives a list of free blocks back to the heap in one turn at the gate.
define private void @pe_give_back(ptr %list) nounwind cold noinline {
entry:
  %none = icmp eq ptr %list, null
  br i1 %none, label %done, label %open
open:
  call void @pe_acquire()
  br label %each
each:
  %p = phi ptr [ %list, %open ], [ %next, %each ]
  %next = load ptr, ptr %p, align 4
  %mag_p = getelementptr i8, ptr %p, i32 -4
  store i32 1110589772, ptr %mag_p, align 4
  call void @pe_unlocked___blood_wasm_free(ptr %p)
  %last = icmp eq ptr %next, null
  br i1 %last, label %close, label %each
close:
  call void @pe_unlock()
  br label %done
done:
  ret void
}

; Takes batches from the class that holds the most, until all shelves together hold at most
; %limit bytes.
define private void @pe_trim(i32 %limit) nounwind cold noinline {
entry:
  br label %again
again:
  %held = load atomic i32, ptr @pe_shelf_bytes monotonic, align 4
  %over = icmp sgt i32 %held, %limit
  br i1 %over, label %look, label %done
look:
  %k = phi i32 [ 1, %again ], [ %next_k, %look ]
  %most = phi i32 [ 0, %again ], [ %most2, %look ]
  %best = phi i32 [ 0, %again ], [ %best2, %look ]
  %shelf = getelementptr inbounds [146 x [16 x i64]], ptr @pe_shelves, i32 0, i32 %k
  %top = load atomic i64, ptr %shelf monotonic, align 8
  %high = lshr i64 %top, 28
  %high32 = trunc i64 %high to i32
  %count = and i32 %high32, 4095
  %each = call i32 @pe_batch_bytes(i32 %k)
  %bytes = mul nuw i32 %count, %each
  %larger = icmp ugt i32 %bytes, %most
  %most2 = select i1 %larger, i32 %bytes, i32 %most
  %best2 = select i1 %larger, i32 %k, i32 %best
  %next_k = add nuw i32 %k, 1
  %more = icmp ult i32 %next_k, 146
  br i1 %more, label %look, label %chosen
chosen:
  %nothing = icmp eq i32 %best2, 0
  br i1 %nothing, label %done, label %take
take:
  %batch = call ptr @pe_shelf_take(i32 %best2)
  call void @pe_give_back(ptr %batch)
  br label %again
done:
  ret void
}

; A batch that its thread has no room for.
define private void @pe_batch_put(i32 %k, ptr %batch) nounwind noinline {
entry:
  %kept = call i1 @pe_shelf_put(i32 %k, ptr %batch)
  br i1 %kept, label %check, label %back
check:
  %held = load atomic i32, ptr @pe_shelf_bytes monotonic, align 4
  %over = icmp sgt i32 %held, 33554432
  br i1 %over, label %trim, label %done
trim:
  tail call void @pe_trim(i32 33554432)
  ret void
back:
  tail call void @pe_give_back(ptr %batch)
  ret void
done:
  ret void
}

; A block straight from the heap. When there is no memory left, what lies on the shelves goes
; back first.
define private ptr @pe_alloc_slow(i32 %size, i32 %align) nounwind cold noinline {
entry:
  call void @pe_acquire()
  %res = call ptr @pe_unlocked___blood_wasm_alloc(i32 %size, i32 %align)
  call void @pe_unlock()
  %held = load atomic i32, ptr @pe_shelf_bytes monotonic, align 4
  %got = icmp ne ptr %res, null
  %bare = icmp slt i32 %held, 1
  %settled = or i1 %got, %bare
  br i1 %settled, label %done, label %again
again:
  call void @pe_trim(i32 0)
  call void @pe_acquire()
  %second = call ptr @pe_unlocked___blood_wasm_alloc(i32 %size, i32 %align)
  call void @pe_unlock()
  ret ptr %second
done:
  ret ptr %res
}

; Everything that is not a live block of a class ends here. The trap comes after the gate is
; open again, so the other threads can go on and report it.
define private void @pe_free_slow(ptr %p) nounwind cold noinline {
entry:
  call void @pe_acquire()
  %blk = call i32 @__blood_wasm_blk_of(ptr %p)
  %live = icmp ne i32 %blk, 0
  br i1 %live, label %free, label %bad
free:
  call void @pe_unlocked___blood_wasm_free(ptr %p)
  call void @pe_unlock()
  ret void
bad:
  call void @pe_unlock()
  call void @__blood_trap_double_free(ptr @.rt_site)
  unreachable
}

; Fills the empty list of class %k from the heap and returns one of the blocks as live. Under
; the gate it only takes runs: as many blocks as are missing, or as fit into the smallest free
; piece that has room for one. Using the small pieces up first keeps the heap from growing
; while it has holes. The runs are cut up after the gate is open again: nobody looks at the
; size of a neighbour in use, and its PREV_USED bit is only changed by atomics. After 16 runs
; the list stays shorter, so that nobody has to wait long.
define private ptr @pe_refill_heap(i32 %k, ptr %cache) nounwind cold noinline {
entry:
  %blocks = call i32 @pe_batch_blocks(i32 %k)
  %each = call i32 @pe_class_bytes(i32 %k)
  call void @pe_acquire()
  br label %look
look:
  %n = phi i32 [ 0, %entry ], [ %n2, %keep ]
  %runs = phi ptr [ null, %entry ], [ %run, %keep ]
  %turn = phi i32 [ 0, %entry ], [ %turn1, %keep ]
  %need = sub nuw i32 %blocks, %n
  %full = icmp eq i32 %need, 0
  %long = icmp eq i32 %turn, 16
  %stop = or i1 %full, %long
  br i1 %stop, label %leave, label %search
search:
  %bin = call i32 @__blood_wasm_find_bin(i32 %k, i32 -1)
  %no_hole = icmp eq i32 %bin, -1
  br i1 %no_hole, label %want, label %hole
hole:
  %slot = getelementptr inbounds [400 x i32], ptr @__blood_wasm_bins, i32 0, i32 %bin
  %blk = load i32, ptr %slot, align 4
  %bp = inttoptr i32 %blk to ptr
  %btag = load i32, ptr %bp, align 4
  %bsz = and i32 %btag, -16
  %room_for = udiv i32 %bsz, %each
  %fit = call i32 @llvm.umin.i32(i32 %need, i32 %room_for)
  br label %want
want:
  %m = phi i32 [ %need, %search ], [ %fit, %hole ]
  %bytes = mul nuw i32 %m, %each
  %usable = sub nuw i32 %bytes, 8
  %run = call ptr @pe_unlocked___blood_wasm_alloc(i32 %usable, i32 16)
  %out = icmp eq ptr %run, null
  br i1 %out, label %leave, label %keep
keep:
  %run_m = getelementptr inbounds i8, ptr %run, i32 4
  store ptr %runs, ptr %run, align 4
  store i32 %m, ptr %run_m, align 4
  %n2 = add nuw i32 %n, %m
  %turn1 = add nuw i32 %turn, 1
  br label %look
leave:
  call void @pe_unlock()
  %nothing = icmp eq ptr %runs, null
  br i1 %nothing, label %single, label %each_run
each_run:
  %r = phi ptr [ %runs, %leave ], [ %r_next, %cut_first ]
  %list0 = phi ptr [ null, %leave ], [ %cp, %cut_first ]
  %r_next = load ptr, ptr %r, align 4
  %r_m_p = getelementptr inbounds i8, ptr %r, i32 4
  %r_m = load i32, ptr %r_m_p, align 4
  br label %cut
cut:
  %left = phi i32 [ %r_m, %each_run ], [ %left1, %cut_one ]
  %list = phi ptr [ %list0, %each_run ], [ %cp, %cut_one ]
  %left1 = sub nuw i32 %left, 1
  %off = mul nuw i32 %left1, %each
  %cp = getelementptr inbounds i8, ptr %r, i32 %off
  %ch = getelementptr inbounds i8, ptr %cp, i32 -8
  %cmag = getelementptr inbounds i8, ptr %cp, i32 -4
  store i32 0, ptr %cmag, align 4
  store ptr %list, ptr %cp, align 4
  %is_first = icmp eq i32 %left1, 0
  br i1 %is_first, label %cut_first, label %cut_one
cut_one:
  %ctag = or i32 %each, 3
  store i32 %ctag, ptr %ch, align 4
  br label %cut
cut_first:
  %behind_m = sub nuw i32 %r_m, 1
  %behind = mul nuw i32 %behind_m, %each
  %first_was = atomicrmw sub ptr %ch, i32 %behind monotonic, align 4
  %more = icmp ne ptr %r_next, null
  br i1 %more, label %each_run, label %fill
fill:
  %rest = load ptr, ptr %cp, align 4
  store ptr %rest, ptr %cache, align 4
  %gap = sub nuw i32 %blocks, %n
  %room = add nuw i32 %gap, 1
  %room_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 1
  store i32 %room, ptr %room_p, align 4
  store i32 1110589772, ptr %cmag, align 4
  ret ptr %cp
single:
  %one_usable = sub nuw i32 %each, 8
  %one = tail call ptr @pe_alloc_slow(i32 %one_usable, i32 16)
  ret ptr %one
}

; The list in use is empty: go on with the spare one, a batch from the shelf or the heap.
define private ptr @pe_refill(i32 %k, ptr %cache) nounwind noinline {
entry:
  %spare_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 2
  %spare = load ptr, ptr %spare_p, align 4
  %has = icmp ne ptr %spare, null
  br i1 %has, label %use_spare, label %shelf
use_spare:
  store ptr null, ptr %spare_p, align 4
  br label %open
shelf:
  %batch = call ptr @pe_shelf_take(i32 %k)
  %got = icmp ne ptr %batch, null
  br i1 %got, label %open, label %heap
open:
  %p = phi ptr [ %spare, %use_spare ], [ %batch, %shelf ]
  %rest = load ptr, ptr %p, align 4
  store ptr %rest, ptr %cache, align 4
  %room_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 1
  store i32 1, ptr %room_p, align 4
  %mag_p = getelementptr inbounds i8, ptr %p, i32 -4
  store i32 1110589772, ptr %mag_p, align 4
  ret ptr %p
heap:
  %res = tail call ptr @pe_refill_heap(i32 %k, ptr %cache)
  ret ptr %res
}

; The list in use has no room, or this is the first block of its class in this thread. A full
; list becomes the spare one, and the spare one goes to the shelf.
define private void @pe_spill(i32 %k, ptr %cache, ptr %p) nounwind noinline {
entry:
  %blocks = call i32 @pe_batch_blocks(i32 %k)
  %full = load ptr, ptr %cache, align 4
  %room = sub nuw i32 %blocks, 1
  %room_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 1
  store ptr null, ptr %p, align 4
  store ptr %p, ptr %cache, align 4
  store i32 %room, ptr %room_p, align 4
  %first = icmp eq ptr %full, null
  br i1 %first, label %done, label %swap
swap:
  %spare_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 2
  %spare = load ptr, ptr %spare_p, align 4
  store ptr %full, ptr %spare_p, align 4
  %had = icmp ne ptr %spare, null
  br i1 %had, label %hand_over, label %done
hand_over:
  tail call void @pe_batch_put(i32 %k, ptr %spare)
  ret void
done:
  ret void
}

; Returns everything that the calling thread has cached. The lists start afresh afterwards.
define private void @pe_cache_empty() nounwind {
entry:
  br label %each
each:
  %k = phi i32 [ 1, %entry ], [ %next_k, %next ]
  %cache = getelementptr inbounds [98 x %PeCache], ptr @pe_cache, i32 0, i32 %k
  %spare_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 2
  %spare = load ptr, ptr %spare_p, align 4
  %list = load ptr, ptr %cache, align 4
  store %PeCache zeroinitializer, ptr %cache, align 4
  %has = icmp ne ptr %spare, null
  br i1 %has, label %whole, label %loose
whole:
  call void @pe_batch_put(i32 %k, ptr %spare)
  br label %loose
loose:
  call void @pe_give_back(ptr %list)
  br label %next
next:
  %next_k = add nuw i32 %k, 1
  %more = icmp ult i32 %next_k, 98
  br i1 %more, label %each, label %done
done:
  ret void
}

; Blocks above 8 KiB and up to 64 KiB of class %k. The first 4 go to the shelf, for the next
; requests. The heap gets the others when nobody else is in it, so that it can join them and
; lists can grow where they lie. While it is busy they go to the shelf too.
define private void @pe_free_large(i32 %k, ptr %p) nounwind noinline {
entry:
  %shelf_p = getelementptr inbounds [146 x [16 x i64]], ptr @pe_shelves, i32 0, i32 %k
  %top = load atomic i64, ptr %shelf_p monotonic, align 8
  %count = and i64 %top, 1099243192320
  %few = icmp ult i64 %count, 1073741824
  br i1 %few, label %shelf, label %many
many:
  %mine = call i1 @pe_try_acquire()
  br i1 %mine, label %heap, label %shelf
heap:
  call void @pe_unlocked___blood_wasm_free(ptr %p)
  call void @pe_unlock()
  ret void
shelf:
  %mag_p = getelementptr inbounds i8, ptr %p, i32 -4
  store i32 0, ptr %mag_p, align 4
  store ptr null, ptr %p, align 4
  tail call void @pe_batch_put(i32 %k, ptr %p)
  ret void
}

define private ptr @pe_alloc_large(i32 %k) nounwind noinline {
entry:
  %p = call ptr @pe_shelf_take(i32 %k)
  %got = icmp ne ptr %p, null
  br i1 %got, label %live, label %heap
live:
  %mag_p = getelementptr inbounds i8, ptr %p, i32 -4
  store i32 1110589772, ptr %mag_p, align 4
  ret ptr %p
heap:
  %each = call i32 @pe_class_bytes(i32 %k)
  %usable = sub nuw i32 %each, 8
  %res = tail call ptr @pe_alloc_slow(i32 %usable, i32 16)
  ret ptr %res
}

; Alignments above 16. A block of the class serves when it happens to lie right, and the one
; that such a request had before is the likeliest: it was freed into the same lists. Without
; this look every such request would add a block of the heap to them.
define private ptr @pe_alloc_aligned(i32 %size, i32 %align) nounwind cold noinline {
entry:
  %al_m1 = sub i32 %align, 1
  %al_and = and i32 %align, %al_m1
  %al_p2 = icmp eq i32 %al_and, 0
  %al_some = icmp ult i32 %al_m1, 4096
  %sz_ok = icmp ule i32 %size, 65536
  %ok0 = and i1 %al_p2, %al_some
  %ok1 = and i1 %ok0, %sz_ok
  br i1 %ok1, label %classed, label %slow
classed:
  %over = add nuw i32 %size, 7
  %below = call i32 @pe_class(i32 %over)
  %k = add nuw i32 %below, 1
  %each = call i32 @pe_class_bytes(i32 %k)
  %usable = sub nuw i32 %each, 8
  %cached = icmp ult i32 %k, 98
  br i1 %cached, label %look, label %large
look:
  %cache = getelementptr inbounds [98 x %PeCache], ptr @pe_cache, i32 0, i32 %k
  %room_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 1
  %list = load ptr, ptr %cache, align 4
  %empty = icmp eq ptr %list, null
  br i1 %empty, label %fetch, label %scan
fetch:
  %spare_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 2
  %spare = load ptr, ptr %spare_p, align 4
  store ptr null, ptr %spare_p, align 4
  %has = icmp ne ptr %spare, null
  br i1 %has, label %open, label %shelf
shelf:
  %batch = call ptr @pe_shelf_take(i32 %k)
  %got = icmp ne ptr %batch, null
  br i1 %got, label %open, label %heap
open:
  %full = phi ptr [ %spare, %fetch ], [ %batch, %shelf ]
  store ptr %full, ptr %cache, align 4
  store i32 0, ptr %room_p, align 4
  br label %scan
scan:
  %p = phi ptr [ %list, %look ], [ %full, %open ], [ %next, %on ]
  %link = phi ptr [ %cache, %look ], [ %cache, %open ], [ %p, %on ]
  %next = load ptr, ptr %p, align 4
  %ua = ptrtoint ptr %p to i32
  %off = and i32 %ua, %al_m1
  %right = icmp eq i32 %off, 0
  br i1 %right, label %take, label %on
on:
  %end = icmp eq ptr %next, null
  br i1 %end, label %heap, label %scan
take:
  store ptr %next, ptr %link, align 4
  %room = load i32, ptr %room_p, align 4
  %room1 = add nuw i32 %room, 1
  store i32 %room1, ptr %room_p, align 4
  br label %live
large:
  %one = call ptr @pe_shelf_take(i32 %k)
  %lgot = icmp ne ptr %one, null
  br i1 %lgot, label %large_look, label %heap
large_look:
  %lua = ptrtoint ptr %one to i32
  %loff = and i32 %lua, %al_m1
  %lright = icmp eq i32 %loff, 0
  br i1 %lright, label %live, label %put_back
put_back:
  call void @pe_batch_put(i32 %k, ptr %one)
  br label %heap
live:
  %res = phi ptr [ %p, %take ], [ %one, %large_look ]
  %mag_p = getelementptr inbounds i8, ptr %res, i32 -4
  store i32 1110589772, ptr %mag_p, align 4
  ret ptr %res
heap:
  %fresh = tail call ptr @pe_alloc_slow(i32 %usable, i32 %align)
  ret ptr %fresh
slow:
  %plain = tail call ptr @pe_alloc_slow(i32 %size, i32 %align)
  ret ptr %plain
}

define private ptr @pe_alloc(i32 %size, i32 %align) nounwind {
entry:
  %al_m1 = sub i32 %align, 1
  %al_and = and i32 %align, %al_m1
  %al_p2 = icmp eq i32 %al_and, 0
  %al_le16 = icmp ult i32 %al_m1, 16
  %sz_ok = icmp ule i32 %size, 65536
  %ok0 = and i1 %al_p2, %al_le16
  %fast = and i1 %ok0, %sz_ok
  br i1 %fast, label %classed, label %slow
classed:
  %over = add nuw i32 %size, 7
  %below = call i32 @pe_class(i32 %over)
  %k = add nuw i32 %below, 1
  %cached = icmp ult i32 %k, 98
  br i1 %cached, label %look, label %large
look:
  %cache = getelementptr inbounds [98 x %PeCache], ptr @pe_cache, i32 0, i32 %k
  %p = load ptr, ptr %cache, align 4
  %empty = icmp eq ptr %p, null
  br i1 %empty, label %refill, label %pop
pop:
  %next = load ptr, ptr %p, align 4
  store ptr %next, ptr %cache, align 4
  %room_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 1
  %room = load i32, ptr %room_p, align 4
  %room1 = add nuw i32 %room, 1
  store i32 %room1, ptr %room_p, align 4
  %mag_p = getelementptr inbounds i8, ptr %p, i32 -4
  store i32 1110589772, ptr %mag_p, align 4
  ret ptr %p
refill:
  %fresh = tail call ptr @pe_refill(i32 %k, ptr %cache)
  ret ptr %fresh
large:
  %big = tail call ptr @pe_alloc_large(i32 %k)
  ret ptr %big
slow:
  %res = tail call ptr @pe_alloc_aligned(i32 %size, i32 %align)
  ret ptr %res
}

; Frees a live block of %bytes with its header, as @pe_block_bytes told them.
define private void @pe_free_known(ptr %p, i32 %bytes) nounwind alwaysinline {
entry:
  %k = call i32 @pe_class(i32 %bytes)
  %cached = icmp ult i32 %k, 98
  br i1 %cached, label %look, label %large
look:
  %mag_p = getelementptr inbounds i8, ptr %p, i32 -4
  store i32 0, ptr %mag_p, align 4
  %cache = getelementptr inbounds [98 x %PeCache], ptr @pe_cache, i32 0, i32 %k
  %room_p = getelementptr inbounds %PeCache, ptr %cache, i32 0, i32 1
  %room = load i32, ptr %room_p, align 4
  %full = icmp eq i32 %room, 0
  br i1 %full, label %spill, label %push
push:
  %old = load ptr, ptr %cache, align 4
  store ptr %old, ptr %p, align 4
  store ptr %p, ptr %cache, align 4
  %room1 = sub nuw i32 %room, 1
  store i32 %room1, ptr %room_p, align 4
  ret void
spill:
  tail call void @pe_spill(i32 %k, ptr %cache, ptr %p)
  ret void
large:
  %shelved = icmp ult i32 %k, 146
  br i1 %shelved, label %shelve, label %slow
shelve:
  tail call void @pe_free_large(i32 %k, ptr %p)
  ret void
slow:
  tail call void @pe_free_slow(ptr %p)
  ret void
}

define private void @pe_free(ptr %p) nounwind {
entry:
  %null = icmp eq ptr %p, null
  br i1 %null, label %done, label %check
check:
  %bytes = call i32 @pe_block_bytes(ptr %p)
  %live = icmp ne i32 %bytes, 0
  br i1 %live, label %known, label %slow
known:
  call void @pe_free_known(ptr %p, i32 %bytes)
  ret void
slow:
  tail call void @pe_free_slow(ptr %p)
  ret void
done:
  ret void
}

; Resizes %p in one turn at the gate: where it lies, or into another block of the heap. The
; copy comes after the gate is open again, since a large one would keep every other thread
; waiting for as long. Null when there is no memory, and when the heap is busy, unless
; %patient. Then %p is as it was. Anything but a live block traps.
define private ptr @pe_resize(ptr %p, i32 %bytes, i1 %patient) nounwind cold noinline {
entry:
  %mine = call i1 @pe_try_acquire()
  br i1 %mine, label %inside, label %busy
busy:
  br i1 %patient, label %queue, label %away
away:
  ret ptr null
queue:
  call void @pe_acquire()
  br label %inside
inside:
  %blk = call i32 @__blood_wasm_blk_of(ptr %p)
  %live = icmp ne i32 %blk, 0
  br i1 %live, label %measure, label %bad
measure:
  %bp = inttoptr i32 %blk to ptr
  %btag = load i32, ptr %bp, align 4
  %sz = and i32 %btag, -16
  %p23 = add nuw i32 %bytes, 23
  %need = and i32 %p23, -16
  %end = add i32 %blk, %sz
  %top = load i32, ptr @__blood_wasm_bump, align 4
  %fits = icmp ule i32 %need, %sz
  %is_last = icmp eq i32 %end, %top
  %easy = or i1 %fits, %is_last
  br i1 %easy, label %here, label %behind
behind:
  %np = inttoptr i32 %end to ptr
  %ntag = load i32, ptr %np, align 4
  %nused = and i32 %ntag, 1
  %nfree = icmp eq i32 %nused, 0
  %nsz = and i32 %ntag, -16
  %gain = select i1 %nfree, i32 %nsz, i32 0
  %both = add i32 %sz, %gain
  %wide = icmp ule i32 %need, %both
  %both_end = add i32 %blk, %both
  %both_last = icmp eq i32 %both_end, %top
  %easy2 = or i1 %wide, %both_last
  br i1 %easy2, label %here, label %move
here:
  %res = call ptr @pe_unlocked_realloc(ptr %p, i32 %bytes)
  call void @pe_unlock()
  ret ptr %res
move:
  %other = call ptr @pe_unlocked___blood_wasm_alloc(i32 %bytes, i32 16)
  call void @pe_unlock()
  %none = icmp eq ptr %other, null
  br i1 %none, label %away, label %copy
copy:
  %use = sub nuw i32 %sz, 8
  %clen = call i32 @llvm.umin.i32(i32 %use, i32 %bytes)
  call void @llvm.memcpy.p0.p0.i32(ptr nonnull align 16 %other, ptr nonnull align 16 %p, i32 %clen, i1 false)
  call void @pe_free_known(ptr %p, i32 %sz)
  ret ptr %other
bad:
  call void @pe_unlock()
  call void @__blood_trap_double_free(ptr @.rt_site)
  unreachable
}

define private ptr @pe_realloc_slow(ptr %p, i32 %bytes) nounwind cold noinline {
entry:
  call void @pe_acquire()
  %res = call ptr @pe_unlocked_realloc(ptr %p, i32 %bytes)
  call void @pe_unlock()
  ret ptr %res
}

define private ptr @pe_realloc(ptr %p, i32 %bytes) nounwind {
entry:
  %hi = icmp ugt i32 %bytes, 2147483631
  br i1 %hi, label %oom, label %chk_null
chk_null:
  %null = icmp eq ptr %p, null
  br i1 %null, label %fresh, label %check
fresh:
  %fp = tail call ptr @pe_alloc(i32 %bytes, i32 16)
  ret ptr %fp
check:
  %sz = call i32 @pe_block_bytes(ptr %p)
  %in_class = icmp ult i32 %sz, 73728
  %small = icmp ule i32 %bytes, 65536
  %live = icmp ne i32 %sz, 0
  %c0 = and i1 %in_class, %small
  %c1 = and i1 %c0, %live
  br i1 %c1, label %classed, label %there
; Blocks of the classes stay when the new size needs the same class or the one below.
classed:
  %old_k = call i32 @pe_class(i32 %sz)
  %over = add nuw i32 %bytes, 7
  %below = call i32 @pe_class(i32 %over)
  %new_k = add nuw i32 %below, 1
  %spare = sub i32 %old_k, %new_k
  %near = icmp ule i32 %spare, 1
  br i1 %near, label %in_place, label %far
far:
  %most_k = call i32 @llvm.umax.i32(i32 %old_k, i32 %new_k)
  %cached = icmp ult i32 %most_k, 98
  br i1 %cached, label %move, label %there
in_place:
  ret ptr %p
; The size is rounded to that of a class, so that a later free finds the one it came from.
there:
  %patient = phi i1 [ true, %check ], [ false, %far ]
  %up = add nuw i32 %bytes, 7
  %up_below = call i32 @pe_class(i32 %up)
  %up_k = add nuw i32 %up_below, 1
  %up_block = call i32 @pe_class_bytes(i32 %up_k)
  %up_bytes = sub nuw i32 %up_block, 8
  %goal = select i1 %small, i32 %up_bytes, i32 %bytes
  %done = call ptr @pe_resize(ptr %p, i32 %goal, i1 %patient)
  %resized = icmp ne ptr %done, null
  br i1 %resized, label %ret_done, label %move_big
ret_done:
  ret ptr %done
move_big:
  %msz = call i32 @pe_block_bytes(ptr %p)
  br label %move
move:
  %old_sz = phi i32 [ %sz, %far ], [ %msz, %move_big ]
  %old_use = sub i32 %old_sz, 8
  %np = call ptr @pe_alloc(i32 %bytes, i32 16)
  %nnull = icmp eq ptr %np, null
  br i1 %nnull, label %tight, label %copy
copy:
  %clen = call i32 @llvm.umin.i32(i32 %old_use, i32 %bytes)
  call void @llvm.memcpy.p0.p0.i32(ptr nonnull align 16 %np, ptr nonnull align 16 %p, i32 %clen, i1 false)
  call void @pe_free_known(ptr %p, i32 %old_sz)
  ret ptr %np
; No memory for a second block. The heap may still grow this one into its neighbours.
tight:
  %last = tail call ptr @pe_realloc_slow(ptr %p, i32 %bytes)
  ret ptr %last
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
;
; The simulation has a crew of its own (role 5), so that its long jobs keep no
; helper from a draw: 192 = wake counter, 193 = active crew, 194 = most threads
; of the simulation, itself included, where 0 sets no limit, 195 = how many of
; the crew are parked. 37 counts the jobs that they completed.
define private i32 @pe_crew_size() nounwind {
  %there = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 193) acquire, align 4
  %most = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 194) monotonic, align 4
  %beside = sub i32 %most, 1
  %fewer = icmp ult i32 %beside, %there
  %n = select i1 %fewer, i32 %beside, i32 %there
  ret i32 %n
}

; Threads for short jobs. Without a crew the simulation borrows idle draw helpers.
define hidden i64 @pe_thread_count() nounwind {
  %role = load i32, ptr @pe_lane
  %owner = icmp ult i32 %role, 2
  %inside = load i32, ptr @pe_inside
  %outside = icmp eq i32 %inside, 0
  %allowed = and i1 %owner, %outside
  %workers = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 1) acquire, align 4
  %crew = call i32 @pe_crew_size()
  %tick = icmp eq i32 %role, 1
  %manned = icmp ne i32 %crew, 0
  %own = and i1 %tick, %manned
  %mine = select i1 %own, i32 %crew, i32 %workers
  %helpers = select i1 %allowed, i32 %mine, i32 0
  %total = add i32 %helpers, 1
  %n = zext i32 %total to i64
  ret i64 %n
}

; Threads for SimPool of Venom, whose jobs can take as long as a tick. So the
; simulation counts only its crew.
define hidden i64 @pe_pool_count() nounwind {
  %role = load i32, ptr @pe_lane
  %tick = icmp eq i32 %role, 1
  %crew = call i32 @pe_crew_size()
  %none = icmp eq i32 %crew, 0
  %alone = and i1 %tick, %none
  %n = call i64 @pe_thread_count()
  %threads = select i1 %alone, i64 1, i64 %n
  ret i64 %threads
}

; SimPool.run_scoped of Venom. The job itself claims its pieces of work, so a
; seat that a thread takes late finds nothing left and costs nothing.
define hidden i8 @pe_pool_run(ptr %job, i64 %seats) nounwind {
entry:
  %threads = call i64 @pe_pool_count()
  %helped = icmp ugt i64 %threads, 1
  %wide = icmp ugt i64 %seats, 1
  %use = and i1 %helped, %wide
  br i1 %use, label %lend, label %here
lend:
  %done = call i8 @pe_thread_dispatch(ptr %job, i64 %seats)
  ret i8 0
here:
  %code = load ptr, ptr %job
  %capture = getelementptr ptr, ptr %job, i32 1
  %env = load ptr, ptr %capture
  %ignored = call fastcc i8 %code(i64 0, ptr %env)
  ret i8 0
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
; As the runtime's own job runner does, a helper sets its scratch memory back
; to where the job found it.
define private void @pe_drain(ptr %base, i1 %helper) nounwind {
entry:
  %scratch = call ptr @llvm.threadlocal.address.p0(ptr @__blood_arena_wm)
  %clean = load i64, ptr %scratch, align 8
  %next = getelementptr i32, ptr %base, i32 1
  %limit = getelementptr i32, ptr %base, i32 2
  %count = load i32, ptr %limit
  %slot = getelementptr i32, ptr %base, i32 3
  %descriptor = load ptr, ptr %slot
  %code = load ptr, ptr %descriptor
  %capture = getelementptr ptr, ptr %descriptor, i32 1
  %env = load ptr, ptr %capture
  %tick = icmp eq ptr %base, getelementptr (i32, ptr @pe_cpu, i32 32)
  %role = load i32, ptr @pe_lane
  %crew = icmp eq i32 %role, 5
  %lent = xor i1 %crew, true
  %guest = and i1 %helper, %lent
  %yielding = and i1 %tick, %guest
  %theirs = select i1 %tick, ptr getelementptr (i32, ptr @pe_cpu, i32 5), ptr getelementptr (i32, ptr @pe_cpu, i32 4)
  %metric = select i1 %crew, ptr getelementptr (i32, ptr @pe_cpu, i32 37), ptr %theirs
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
  call void @__blood_arena_restore(i64 %clean)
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
  store atomic i32 %count, ptr %limit monotonic, align 4
  store ptr %descriptor, ptr %slot
  store atomic i32 0, ptr %fault monotonic, align 4
  store ptr %base, ptr @pe_owned
  store atomic i32 1, ptr %base seq_cst, align 4
  %crew = call i32 @pe_crew_size()
  %manned = icmp ne i32 %crew, 0
  %own = and i1 %tick, %manned
  br i1 %own, label %crewed, label %borrowed
crewed:
  ; Who still watches needs no call. So the phases of a tick after the first wake nobody.
  %signal = atomicrmw add ptr getelementptr (i32, ptr @pe_cpu, i32 192), i32 1 seq_cst
  %asleep = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 195) seq_cst, align 4
  %there = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 193) monotonic, align 4
  %awake = sub i32 %there, %asleep
  %others = sub i32 %count, 1
  %few = icmp ult i32 %others, %crew
  %wanted = select i1 %few, i32 %others, i32 %crew
  %missing = sub i32 %wanted, %awake
  %short = icmp sgt i32 %missing, 0
  br i1 %short, label %rouse, label %work
rouse:
  %up = call i32 @llvm.wasm.memory.atomic.notify(ptr getelementptr (i32, ptr @pe_cpu, i32 192), i32 %missing)
  br label %work
borrowed:
  %pulse = atomicrmw add ptr @pe_cpu, i32 1 release
  %woke = call i32 @llvm.wasm.memory.atomic.notify(ptr @pe_cpu, i32 16)
  br label %work
work:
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

; Takes a seat in the lane of the simulation if one is free. Returns 0 if there is none.
define private i32 @pe_crew_join() nounwind {
entry:
  %lane = getelementptr i32, ptr @pe_cpu, i32 32
  br label %look
look:
  %state = load atomic i32, ptr %lane acquire, align 4
  %open = trunc i32 %state to i1
  br i1 %open, label %seats, label %no
seats:
  %next = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 33) monotonic, align 4
  %limit = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 34) monotonic, align 4
  %left = icmp ult i32 %next, %limit
  br i1 %left, label %room, label %no
room:
  %joined = lshr i32 %state, 1
  %most = call i32 @pe_crew_size()
  %free = icmp ult i32 %joined, %most
  br i1 %free, label %join, label %no
join:
  %taken = add i32 %state, 2
  %pair = cmpxchg ptr %lane, i32 %state, i32 %taken acq_rel acquire
  %yes = extractvalue { i32, i1 } %pair, 1
  br i1 %yes, label %work, label %look
work:
  store ptr %lane, ptr @pe_claimed
  call void @pe_drain(ptr %lane, i1 true)
  call void @pe_leave(ptr %lane)
  ret i32 1
no:
  ret i32 0
}

; One of the crew works as long as there is work and then watches for more. The phases of a
; tick follow each other closely, and waking a parked thread takes longer than most of them
; are apart. Returns when it is time to park.
define void @pe_crew_help() "wasm-export-name"="pe_crew_help" {
entry:
  br label %look
look:
  %budget = phi i32 [ 0, %entry ], [ 40000, %look ], [ %left, %news ]
  %seen = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 192) acquire, align 4
  %did = call i32 @pe_crew_join()
  %worked = icmp ne i32 %did, 0
  br i1 %worked, label %look, label %watch
watch:
  %left = phi i32 [ %budget, %look ], [ %less, %wait ]
  %now = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 192) monotonic, align 4
  %same = icmp eq i32 %now, %seen
  br i1 %same, label %idle, label %news
news:
  %stop = load atomic i32, ptr getelementptr (i32, ptr @pe_cpu, i32 2) monotonic, align 4
  %stopping = icmp ne i32 %stop, 0
  br i1 %stopping, label %done, label %look
idle:
  %cold = icmp eq i32 %left, 0
  br i1 %cold, label %done, label %wait
wait:
  %less = sub i32 %left, 1
  br label %watch
done:
  ret void
}

define i32 @pe_prepare_help() "wasm-export-name"="pe_prepare_help" {
entry:
  %crew = call i32 @pe_crew_size()
  %manned = icmp ne i32 %crew, 0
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
  br i1 %unasked, label %spare_tick, label %yes
spare_tick:
  br i1 %manned, label %check_warm, label %last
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
  %asked = select i1 %manned, i32 0, i32 %w3
  %o01 = or i32 %w0, %w1
  %o23 = or i32 %w2, %asked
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

; Called in a worker that ends or has failed, after its callback stack has unwound. It also
; returns the free blocks that the worker has cached.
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
  call void @pe_cache_empty()
  ret void
}
