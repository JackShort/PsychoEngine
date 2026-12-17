(module
  ;; Simulation ABI 2. Field labels use FNV-1a 32 over UTF-8.
  (import "psy_v2" "param"  (func $param  (param i32 i32 i32 i32 i32) (result i32)))
  (import "psy_v2" "result" (func $result (param i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "state_ptr") (result i32) i32.const 256)
  (func (export "step") (param i32) (result i32)
    ;; A read-only query must discard this scratch write.
    (if (i32.load (i32.const 256)) (then unreachable))
    (i32.store (i32.const 256) (i32.const 1))

    ;; point at 0, diagnostic trap at x=9 to check failed calls.
    i32.const 414084241 i32.const 0 i32.const 3 i32.const 0 i32.const 0 call $param drop
    (if (f32.eq (f32.load (i32.const 0)) (f32.const 9)) (then unreachable))

    ;; No specialized algorithm. Return a constant, mark x < 0 outside.
    (f32.store (i32.const 16) (f32.const 1.25))
    (f32.store (i32.const 24) (f32.const 1))
    (f32.store (i32.const 44) (f32.const 0.25))
    (i32.store (i32.const 48) (f32.ge (f32.load (i32.const 0)) (f32.const 0)))
    ;; height, normal, velocity, foam, wet.
    i32.const 3585981250 i32.const 16 i32.const 1 i32.const 0 i32.const 0 call $result drop
    i32.const 3867909202 i32.const 20 i32.const 3 i32.const 0 i32.const 0 call $result drop
    i32.const 846470194 i32.const 32 i32.const 3 i32.const 0 i32.const 0 call $result drop
    i32.const 1077441436 i32.const 44 i32.const 1 i32.const 0 i32.const 0 call $result drop
    i32.const 567924967 i32.const 48 i32.const 1 i32.const 0 i32.const 0 call $result drop
    i32.const 0))
