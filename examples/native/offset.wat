;; Portable query with the same field names and float32 arithmetic as offset.c.
;; Each field token is the FNV-1a value of the exact UTF-8 name.
(module
  (import "psy_v2" "param" (func $get (param i32 i32 i32 i32 i32) (result i32)))
  (import "psy_v2" "result" (func $set (param i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "step") (param $method i32) (result i32)
    ;; Only expose offset.
    (if (i32.ne (local.get $method) (i32.const 0x14c8d3ca))
      (then (return (i32.const 2))))
    ;; delta, point
    i32.const 0x6b017c21 i32.const 0  i32.const 3 i32.const 0 i32.const 0 call $get drop
    i32.const 0x18ae6c91 i32.const 12 i32.const 3 i32.const 0 i32.const 0 call $get drop
    i32.const 24 i32.const 0 f32.load i32.const 12 f32.load f32.add f32.store
    i32.const 28 i32.const 4 f32.load i32.const 16 f32.load f32.add f32.store
    i32.const 32 i32.const 8 f32.load i32.const 20 f32.load f32.add f32.store
    ;; position
    i32.const 0x934f4e0a i32.const 24 i32.const 3 i32.const 0 i32.const 0 call $set drop
    i32.const 0))
