(component
  (core module $pulse
    (memory (export "memory") 1 1)
    (global $next (mut i32) (i32.const 2048))
    (global $messages (mut i32) (i32.const 0))
    (global $highlights (mut i32) (i32.const 0))
    (global $gap (mut i32) (i32.const 0))

    (data (i32.const 256) "Channel pulse\0aMessages: 000\0aHighlights: 000\0aCap: 999")
    (data (i32.const 320) "\0aSome messages may have been missed.")
    (data (i32.const 384) "Channel pulse: 000 messages, 000 highlights.")

    ;; Canonical lowering allocates each input separately. Reuse the input
    ;; region only after the event has finished reading all three strings.
    (func (export "realloc") (param $old i32) (param $old-size i32)
      (param $align i32) (param $size i32) (result i32)
      (local $ptr i32)
      (local.set $ptr
        (i32.and
          (i32.add (global.get $next) (i32.sub (local.get $align) (i32.const 1)))
          (i32.sub (i32.const 0) (local.get $align))))
      (if (i32.gt_u (local.get $size) (i32.sub (i32.const 65536) (local.get $ptr)))
        (then unreachable))
      (global.set $next (i32.add (local.get $ptr) (local.get $size)))
      (if (i32.ne (local.get $old) (i32.const 0))
        (then
          (memory.copy (local.get $ptr) (local.get $old)
            (select (local.get $old-size) (local.get $size)
              (i32.lt_u (local.get $old-size) (local.get $size))))))
      (local.get $ptr))

    (func $increment (param $n i32) (result i32)
      (i32.add (local.get $n) (i32.lt_u (local.get $n) (i32.const 999))))

    (func $digits (param $ptr i32) (param $n i32)
      (i32.store8 (local.get $ptr)
        (i32.add (i32.const 48) (i32.div_u (local.get $n) (i32.const 100))))
      (i32.store8 offset=1 (local.get $ptr)
        (i32.add (i32.const 48)
          (i32.rem_u (i32.div_u (local.get $n) (i32.const 10)) (i32.const 10))))
      (i32.store8 offset=2 (local.get $ptr)
        (i32.add (i32.const 48) (i32.rem_u (local.get $n) (i32.const 10)))))

    (func (export "event") (param $kind i32) (param $kind-len i32)
      (param $value i32) (param $value-len i32)
      (param $author i32) (param $author-len i32) (param $highlight i32) (result i32)
      (local $share i32)
      (local $panel-len i32)
      ;; Four-byte kind strings: chat and gap are handled independently.
      (if (i32.and (i32.eq (local.get $kind-len) (i32.const 4))
                   (i32.eq (i32.load (local.get $kind)) (i32.const 0x74616863)))
        (then
          (global.set $messages (call $increment (global.get $messages)))
          (if (local.get $highlight)
            (then (global.set $highlights (call $increment (global.get $highlights)))))))
      (if (i32.and (i32.eq (local.get $kind-len) (i32.const 3))
                   (i32.eq (i32.load16_u (local.get $kind)) (i32.const 0x6167)))
        (then
          (if (i32.eq (i32.load8_u offset=2 (local.get $kind)) (i32.const 112))
            (then (global.set $gap (i32.const 1))))))
      (if (i32.and (i32.eq (local.get $kind-len) (i32.const 6))
                   (i32.and
                     (i32.eq (i32.load (local.get $kind)) (i32.const 0x69746361))
                     (i32.eq (i32.load16_u offset=4 (local.get $kind)) (i32.const 0x6e6f))))
        (then
          (if (i32.eq (local.get $value-len) (i32.const 5))
            (then
              (if (i32.and
                    (i32.eq (i32.load (local.get $value)) (i32.const 0x65736552))
                    (i32.eq (i32.load8_u offset=4 (local.get $value)) (i32.const 116)))
                (then
                  (global.set $messages (i32.const 0))
                  (global.set $highlights (i32.const 0))
                  (global.set $gap (i32.const 0))))
              (if (i32.and
                    (i32.eq (i32.load (local.get $value)) (i32.const 0x72616853))
                    (i32.eq (i32.load8_u offset=4 (local.get $value)) (i32.const 101)))
                (then (local.set $share (i32.const 1))))))))

      (memory.copy (i32.const 1024) (i32.const 256) (i32.const 52))
      (call $digits (i32.const 1048) (global.get $messages))
      (call $digits (i32.const 1064) (global.get $highlights))
      (local.set $panel-len (i32.const 52))
      (if (global.get $gap)
        (then
          (memory.copy (i32.const 1076) (i32.const 320) (i32.const 36))
          (local.set $panel-len (i32.const 88))))
      ;; The indirect result is (string pointer, length, option tag, pointer, length).
      (i32.store (i32.const 0) (i32.const 1024))
      (i32.store (i32.const 4) (local.get $panel-len))
      (i32.store (i32.const 8) (local.get $share))
      (if (local.get $share)
        (then
          (memory.copy (i32.const 1152) (i32.const 384) (i32.const 44))
          (call $digits (i32.const 1167) (global.get $messages))
          (call $digits (i32.const 1181) (global.get $highlights))
          (i32.store (i32.const 12) (i32.const 1152))
          (i32.store (i32.const 16) (i32.const 44))))
      (global.set $next (i32.const 2048))
      (i32.const 0)))

  (core instance $pulse (instantiate $pulse))
  (alias core export $pulse "memory" (core memory $memory))
  (alias core export $pulse "realloc" (core func $realloc))
  (alias core export $pulse "event" (core func $event))
  (type $event-type (func
    (param "kind" string) (param "value" string) (param "author" string)
    (param "highlight" bool) (result (tuple string (option string)))))
  (func $on-event (type $event-type)
    (canon lift (core func $event) (memory $memory) (realloc $realloc)))
  (export "on-event" (func $on-event))
)
