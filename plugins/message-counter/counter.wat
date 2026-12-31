(component
  (core module $counter
    (memory (export "memory") 1 1)
    (data (i32.const 16) "Counted five demo channel messages.")
    (global $next (mut i32) (i32.const 128))
    (global $count (mut i32) (i32.const 0))

    ;; The host allocates three bounded UTF-8 strings per call. Only fresh,
    ;; byte-aligned allocations are needed for this component's inputs.
    (func (export "realloc") (param i32 i32 i32) (param $size i32) (result i32)
      (local $address i32)
      global.get $next
      local.tee $address
      local.get $size
      i32.add
      global.set $next
      local.get $address)

    ;; Three strings flatten to six i32s; highlight is the seventh i32.
    ;; Return option<string> indirectly: tag at 0, pointer at 4, length at 8.
    (func (export "count") (param i32 i32 i32 i32 i32 i32 i32) (result i32)
      global.get $count
      i32.const 1
      i32.add
      global.set $count
      global.get $count
      i32.const 5
      i32.eq
      if
        i32.const 0
        global.set $count
        i32.const 0
        i32.const 1
        i32.store8
        i32.const 4
        i32.const 16
        i32.store
        i32.const 8
        i32.const 35
        i32.store
      else
        i32.const 0
        i32.const 0
        i32.store8
      end
      i32.const 0)

    (func (export "finish") (param i32)
      i32.const 128
      global.set $next))

  (core instance $counter (instantiate $counter))
  (alias core export $counter "memory" (core memory $memory))
  (alias core export $counter "realloc" (core func $realloc))
  (alias core export $counter "count" (core func $count))
  (alias core export $counter "finish" (core func $finish))

  (type $handler-type
    (func (param "channel" string) (param "nick" string) (param "text" string)
      (param "highlight" bool) (result (option string))))
  (func $handler (type $handler-type)
    (canon lift (core func $count) (memory $memory) (realloc $realloc) (post-return $finish)))
  (export "on-message" (func $handler))
)
