(module
  (import "psy_v1" "arg" (func $arg (param i32) (result i32)))
  (import "psy_v1" "emit" (func $emit (param i32)))
  (func (export "run") (param i32) (result i32)
    (local $phase i32)
    i32.const 0 call $arg local.tee $phase
    i32.const 0 i32.ge_s
    local.get $phase i32.const 1 call $arg i32.lt_s i32.and
    if (result i32)
      local.get $phase call $emit
      i32.const 1
    else
      i32.const 0
    end))
