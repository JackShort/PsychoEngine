; The freestanding Venom runtime has one linear-memory heap. Keep its bin lists
; shared, serialize their three modifying entry points, and leave all scratch
; data thread-local. The lock has a fast uncontended path and a parked path.
@pe_heap_gate = private global i32 0, align 64
@pe_cpu = private global [192 x i32] zeroinitializer, align 64
@pe_lane = private thread_local global i32 0, align 4
@pe_inside = private thread_local global i32 0, align 4
@pe_owned = private thread_local global ptr null, align 4
@pe_claimed = private thread_local global ptr null, align 4
declare i32 @llvm.wasm.memory.atomic.wait32(ptr, i32, i64)
declare i32 @llvm.wasm.memory.atomic.notify(ptr, i32)

define private void @pe_acquire() nounwind {
entry:
  %fast = cmpxchg ptr @pe_heap_gate, i32 0, i32 1 acquire monotonic
  %got = extractvalue { i32, i1 } %fast, 1
  br i1 %got, label %done, label %slow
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
  %woke = call i32 @llvm.wasm.memory.atomic.notify(ptr @pe_cpu, i32 4)
  call void @pe_drain(ptr %base, i1 false)
  %was = atomicrmw and ptr %base, i32 -2 acq_rel
  br label %join
join:
  %remaining = load atomic i32, ptr %base acquire, align 4
  %released = icmp eq i32 %remaining, 0
  br i1 %released, label %joined, label %wait
wait:
  %slept = call i32 @llvm.wasm.memory.atomic.wait32(ptr %base, i32 %remaining, i64 -1)
  br label %join
joined:
  store ptr null, ptr @pe_owned
  store ptr null, ptr %slot
  %failed = load atomic i32, ptr %fault acquire, align 4
  %ok = icmp eq i32 %failed, 0
  br i1 %ok, label %done, label %bad
bad:
  call void @llvm.trap()
  unreachable
done:
  store i32 %initial, ptr @pe_inside
  ret i8 0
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
  %draw = call i32 @pe_join(ptr getelementptr (i32, ptr @pe_cpu, i32 16))
  %idle = icmp eq i32 %draw, 0
  br i1 %idle, label %spare, label %yes
spare:
  %tick = call i32 @pe_join(ptr getelementptr (i32, ptr @pe_cpu, i32 32))
  ret i32 %tick
yes:
  ret i32 1
}

; Only called in the failing worker, after its callback stack has unwound.
define void @pe_prepare_stopped() "wasm-export-name"="pe_prepare_stopped" {
  %posted = load ptr, ptr @pe_owned
  %borrowed = icmp ne ptr %posted, null
  br i1 %borrowed, label %close, label %check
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
  store ptr null, ptr @pe_owned
  store i32 0, ptr @pe_inside
  br label %check
check:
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
