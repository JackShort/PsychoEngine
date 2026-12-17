(module
  (import "psy_v1" "arg" (func $arg (param i32) (result i32)))
  (import "psy_v1" "tick" (func $tick (result i32)))
  (func (export "run") (param i32) (result i32)
    (local $period i32)
    i32.const 0 call $arg local.tee $period
    i32.const 0 i32.gt_s
    if (result i32)
      call $tick local.get $period i32.rem_u
    else
      i32.const -1
    end))
