(component
  (core module $tally
    (memory (export "memory") 1 1)
    (global $a (mut i32) (i32.const 0))
    (global $b (mut i32) (i32.const 0))

    (data (i32.const 16) "Quick tally\0aA: ")
    (data (i32.const 32) "   B: ")
    (data (i32.const 40) "\0aVotes are local.")

    ;; Each call needs only one fresh, byte-aligned UTF-8 input allocation.
    ;; Use the same input buffer on every call, separate from the return value.
    (func (export "realloc") (param i32 i32 i32) (param $size i32) (result i32)
      (if (i32.gt_u (local.get $size) (i32.const 65408))
        (then unreachable))
      (i32.const 128))

    (func $increment (param $count i32) (result i32)
      (i32.add (local.get $count) (i32.lt_u (local.get $count) (i32.const 99))))

    (func $write-count (param $cursor i32) (param $count i32) (result i32)
      (if (i32.ge_u (local.get $count) (i32.const 10))
        (then
          (i32.store8 (local.get $cursor)
            (i32.add (i32.const 48) (i32.div_u (local.get $count) (i32.const 10))))
          (local.set $cursor (i32.add (local.get $cursor) (i32.const 1)))))
      (i32.store8 (local.get $cursor)
        (i32.add (i32.const 48) (i32.rem_u (local.get $count) (i32.const 10))))
      (i32.add (local.get $cursor) (i32.const 1)))

    (func (export "command") (param $input i32) (param $length i32) (result i32)
      (local $cursor i32)
      (if (i32.eq (local.get $length) (i32.const 1))
        (then
          (if (i32.eq (i32.load8_u (local.get $input)) (i32.const 65)) ;; A
            (then (global.set $a (call $increment (global.get $a)))))
          (if (i32.eq (i32.load8_u (local.get $input)) (i32.const 66)) ;; B
            (then (global.set $b (call $increment (global.get $b)))))))
      (if (i32.eq (local.get $length) (i32.const 5))
        (then
          ;; Match the little-endian bytes "Rese", then "t".
          (if (i32.and
                (i32.eq (i32.load (local.get $input)) (i32.const 0x65736552))
                (i32.eq (i32.load8_u offset=4 (local.get $input)) (i32.const 116)))
            (then
              (global.set $a (i32.const 0))
              (global.set $b (i32.const 0))))))

      ;; Render into the output buffer at 64. The indirect string result is
      ;; a pointer at address 0 and a byte length at address 4.
      (memory.copy (i32.const 64) (i32.const 16) (i32.const 15))
      (local.set $cursor (call $write-count (i32.const 79) (global.get $a)))
      (memory.copy (local.get $cursor) (i32.const 32) (i32.const 6))
      (local.set $cursor
        (call $write-count (i32.add (local.get $cursor) (i32.const 6)) (global.get $b)))
      (memory.copy (local.get $cursor) (i32.const 40) (i32.const 17))
      (i32.store (i32.const 0) (i32.const 64))
      (i32.store (i32.const 4)
        (i32.sub (i32.add (local.get $cursor) (i32.const 17)) (i32.const 64)))
      (i32.const 0)))

  (core instance $tally (instantiate $tally))
  (alias core export $tally "memory" (core memory $memory))
  (alias core export $tally "realloc" (core func $realloc))
  (alias core export $tally "command" (core func $command))

  (type $command-type (func (param "input" string) (result string)))
  (func $on-command (type $command-type)
    (canon lift (core func $command) (memory $memory) (realloc $realloc)))
  (export "on-command" (func $on-command))
)
