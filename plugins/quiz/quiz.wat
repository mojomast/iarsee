(component
  (core module $quiz
    (memory (export "memory") 1 1)
    (global $heap (mut i32) (i32.const 4096))
    (global $panel-end (mut i32) (i32.const 2304))
    (global $round (mut i32) (i32.const -1))
    (global $revealed (mut i32) (i32.const 0))
    (global $a (mut i32) (i32.const 0))
    (global $b (mut i32) (i32.const 0))
    (global $gap (mut i32) (i32.const 0))

    ;; Null-terminated tokens and UI fragments. Inputs never enter these buffers.
    (data (i32.const 32) "request\00command\00action\00gap\00ask\00next\00reveal\00reset\00a\00b\00")
    (data (i32.const 128) "Channel trivia\00")
    (data (i32.const 160) " | Question \00")
    (data (i32.const 192) "\0aChoose Ask to start, then review and send the draft.\00")
    (data (i32.const 256) "\0aLocal commands: /app quiz ask, next, reveal or reset.\00")
    (data (i32.const 320) "\0aResponses: \00")
    (data (i32.const 352) " (repeat answers count).\00")
    (data (i32.const 384) "\0aAsk drafts this question again; Reveal closes the round.\00")
    (data (i32.const 448) "\0aA: \00")
    (data (i32.const 464) " | B: \00")
    (data (i32.const 480) " | Correct: \00")
    (data (i32.const 496) " of \00")
    (data (i32.const 512) " responses\00")
    (data (i32.const 544) "\0aRound closed. Choose Next for another question.\00")
    (data (i32.const 608) "\0aSome responses may have been missed.\00")
    (data (i32.const 672) "\0aLimit reached: only the first 999 responses are counted.\00")
    (data (i32.const 736) " Reply !quiz A or !quiz B.\00")

    ;; Each round has 256 bytes: draft at the start, reveal text at +160.
    ;; Correct options alternate B, A, B, A.
    (data (i32.const 1024) "Trivia: Which planet has the hotter surface? A) Mercury B) Venus. Reply !quiz A or !quiz B.\00")
    (data (i32.const 1184) "\0aAnswer: B) Venus. Its thick atmosphere traps heat.\00")
    (data (i32.const 1280) "Trivia: Which ocean is larger? A) Pacific B) Atlantic. Reply !quiz A or !quiz B.\00")
    (data (i32.const 1440) "\0aAnswer: A) Pacific. It covers about one-third of Earth's surface.\00")
    (data (i32.const 1536) "Trivia: Which element has the symbol Ag? A) Gold B) Silver. Reply !quiz A or !quiz B.\00")
    (data (i32.const 1696) "\0aAnswer: B) Silver. Ag comes from the Latin argentum; gold is Au.\00")
    (data (i32.const 1792) "Trivia: How many sides does a hexagon have? A) Six B) Eight. Reply !quiz A or !quiz B.\00")
    (data (i32.const 1952) "\0aAnswer: A) Six. An eight-sided polygon is an octagon.\00")

    ;; Canonical lowering allocates the event strings separately. Reclaim them
    ;; after the event; results point only to the panel and static question data.
    (func (export "realloc") (param $old i32) (param $old-size i32)
      (param $align i32) (param $size i32) (result i32)
      (local $ptr i32)
      (local.set $ptr
        (i32.and
          (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
          (i32.sub (i32.const 0) (local.get $align))))
      (if (i32.gt_u (local.get $size) (i32.sub (i32.const 65536) (local.get $ptr)))
        (then unreachable))
      (global.set $heap (i32.add (local.get $ptr) (local.get $size)))
      (if (local.get $old)
        (then
          (memory.copy (local.get $ptr) (local.get $old)
            (select (local.get $old-size) (local.get $size)
              (i32.lt_u (local.get $old-size) (local.get $size))))))
      (local.get $ptr))

    (func $length (param $text i32) (result i32)
      (local $end i32)
      (local.set $end (local.get $text))
      (block $done
        (loop $scan
          (br_if $done (i32.eqz (i32.load8_u (local.get $end))))
          (local.set $end (i32.add (local.get $end) (i32.const 1)))
          (br $scan)))
      (i32.sub (local.get $end) (local.get $text)))

    ;; Compare a whole input token, folding only ASCII capital letters.
    (func $matches (param $input i32) (param $len i32) (param $token i32) (result i32)
      (local $index i32)
      (local $byte i32)
      (if (i32.ne (local.get $len) (call $length (local.get $token)))
        (then (return (i32.const 0))))
      (block $done
        (loop $compare
          (br_if $done (i32.eq (local.get $index) (local.get $len)))
          (local.set $byte (i32.load8_u (i32.add (local.get $input) (local.get $index))))
          (if (i32.le_u (i32.sub (local.get $byte) (i32.const 65)) (i32.const 25))
            (then (local.set $byte (i32.add (local.get $byte) (i32.const 32)))))
          (if (i32.ne (local.get $byte)
                      (i32.load8_u (i32.add (local.get $token) (local.get $index))))
            (then (return (i32.const 0))))
          (local.set $index (i32.add (local.get $index) (i32.const 1)))
          (br $compare)))
      (i32.const 1))

    (func $space (param $byte i32) (result i32)
      (i32.or (i32.eq (local.get $byte) (i32.const 32))
              (i32.eq (local.get $byte) (i32.const 9))))

    (func $trim (param $ptr i32) (param $len i32) (result i32 i32)
      (block $left-done
        (loop $left
          (br_if $left-done (i32.eqz (local.get $len)))
          (br_if $left-done (i32.eqz (call $space (i32.load8_u (local.get $ptr)))))
          (local.set $ptr (i32.add (local.get $ptr) (i32.const 1)))
          (local.set $len (i32.sub (local.get $len) (i32.const 1)))
          (br $left)))
      (block $right-done
        (loop $right
          (br_if $right-done (i32.eqz (local.get $len)))
          (br_if $right-done
            (i32.eqz (call $space
              (i32.load8_u (i32.add (local.get $ptr) (i32.sub (local.get $len) (i32.const 1)))))))
          (local.set $len (i32.sub (local.get $len) (i32.const 1)))
          (br $right)))
      (local.get $ptr)
      (local.get $len))

    (func $new-round (param $index i32)
      (global.set $round (local.get $index))
      (global.set $revealed (i32.const 0))
      (global.set $a (i32.const 0))
      (global.set $b (i32.const 0))
      (global.set $gap (i32.const 0)))

    (func $accepting (result i32)
      (i32.and (i32.ge_s (global.get $round) (i32.const 0))
               (i32.eqz (global.get $revealed))))

    (func $total (result i32)
      (i32.add (global.get $a) (global.get $b)))

    (func $prompt (result i32)
      (i32.add (i32.const 1024) (i32.mul (global.get $round) (i32.const 256))))

    (func $operator (param $value i32) (param $len i32) (result i32)
      (if (call $matches (local.get $value) (local.get $len) (i32.const 59)) ;; ask
        (then
          (if (i32.lt_s (global.get $round) (i32.const 0))
            (then (call $new-round (i32.const 0))))
          (if (call $accepting)
            (then (return (call $prompt))))))
      (if (call $matches (local.get $value) (local.get $len) (i32.const 63)) ;; next
        (then
          (call $new-round
            (i32.rem_u (i32.add (global.get $round) (i32.const 1)) (i32.const 4)))
          (return (call $prompt))))
      (if (call $matches (local.get $value) (local.get $len) (i32.const 68)) ;; reveal
        (then
          (if (call $accepting)
            (then (global.set $revealed (i32.const 1))))))
      (if (call $matches (local.get $value) (local.get $len) (i32.const 75)) ;; reset
        (then (call $new-round (i32.const -1))))
      (i32.const 0))

    (func $response (param $value i32) (param $len i32)
      (if (i32.and (call $accepting) (i32.lt_u (call $total) (i32.const 999)))
        (then
          (if (call $matches (local.get $value) (local.get $len) (i32.const 81)) ;; a
            (then (global.set $a (i32.add (global.get $a) (i32.const 1)))))
          (if (call $matches (local.get $value) (local.get $len) (i32.const 83)) ;; b
            (then (global.set $b (i32.add (global.get $b) (i32.const 1))))))))

    (func $append (param $ptr i32) (param $len i32)
      (memory.copy (global.get $panel-end) (local.get $ptr) (local.get $len))
      (global.set $panel-end (i32.add (global.get $panel-end) (local.get $len))))

    (func $text (param $ptr i32)
      (call $append (local.get $ptr) (call $length (local.get $ptr))))

    (func $char (param $byte i32)
      (i32.store8 (global.get $panel-end) (local.get $byte))
      (global.set $panel-end (i32.add (global.get $panel-end) (i32.const 1))))

    (func $digits (param $n i32)
      (call $char (i32.add (i32.const 48) (i32.div_u (local.get $n) (i32.const 100))))
      (call $char (i32.add (i32.const 48)
        (i32.rem_u (i32.div_u (local.get $n) (i32.const 10)) (i32.const 10))))
      (call $char (i32.add (i32.const 48) (i32.rem_u (local.get $n) (i32.const 10)))))

    (func $panel
      (global.set $panel-end (i32.const 2304))
      (call $text (i32.const 128))
      (if (i32.lt_s (global.get $round) (i32.const 0))
        (then
          (call $text (i32.const 192))
          (call $text (i32.const 256))
          (return)))
      (call $text (i32.const 160))
      (call $char (i32.add (i32.const 49) (global.get $round)))
      (call $char (i32.const 47)) ;; /
      (call $char (i32.const 52)) ;; 4
      (call $char (i32.const 10))
      (if (global.get $revealed)
        (then
          ;; Leave the reply instruction off the closed question.
          (call $append (call $prompt)
            (i32.sub (call $length (call $prompt)) (call $length (i32.const 736))))
          (call $text (i32.add (call $prompt) (i32.const 160)))
          (call $text (i32.const 448))
          (call $digits (global.get $a))
          (call $text (i32.const 464))
          (call $digits (global.get $b))
          (call $text (i32.const 480))
          (call $digits (select (global.get $a) (global.get $b)
            (i32.and (global.get $round) (i32.const 1))))
          (call $text (i32.const 496))
          (call $digits (call $total))
          (call $text (i32.const 512))
          (call $text (i32.const 544)))
        (else
          (call $text (call $prompt))
          (call $text (i32.const 320))
          (call $digits (call $total))
          (call $text (i32.const 352))
          (call $text (i32.const 384))))
      (if (global.get $gap)
        (then (call $text (i32.const 608))))
      (if (i32.eq (call $total) (i32.const 999))
        (then (call $text (i32.const 672)))))

    (func (export "event") (param $kind i32) (param $kind-len i32)
      (param $value i32) (param $value-len i32)
      (param $author i32) (param $author-len i32) (param $highlight i32) (result i32)
      (local $draft i32)
      ;; Gaps only make the currently accepting round's tally incomplete.
      (if (call $matches (local.get $kind) (local.get $kind-len) (i32.const 55)) ;; gap
        (then
          (if (call $accepting)
            (then (global.set $gap (i32.const 1))))))
      ;; Bound whitespace scanning and reject oversized arguments as a whole.
      (if (i32.le_u (local.get $value-len) (i32.const 32))
        (then
          (call $trim (local.get $value) (local.get $value-len))
          (local.set $value-len)
          (local.set $value)
          (if (call $matches (local.get $kind) (local.get $kind-len) (i32.const 32)) ;; request
            (then (call $response (local.get $value) (local.get $value-len))))
          (if (i32.or
                (call $matches (local.get $kind) (local.get $kind-len) (i32.const 40)) ;; command
                (call $matches (local.get $kind) (local.get $kind-len) (i32.const 48))) ;; action
            (then (local.set $draft (call $operator (local.get $value) (local.get $value-len)))))))
      (call $panel)
      ;; Indirect result: panel (ptr, len), option tag, draft (ptr, len).
      (i32.store (i32.const 0) (i32.const 2304))
      (i32.store (i32.const 4) (i32.sub (global.get $panel-end) (i32.const 2304)))
      (i32.store (i32.const 8) (i32.ne (local.get $draft) (i32.const 0)))
      (if (local.get $draft)
        (then
          (i32.store (i32.const 12) (local.get $draft))
          (i32.store (i32.const 16) (call $length (local.get $draft)))))
      (global.set $heap (i32.const 4096))
      (i32.const 0)))

  (core instance $quiz (instantiate $quiz))
  (alias core export $quiz "memory" (core memory $memory))
  (alias core export $quiz "realloc" (core func $realloc))
  (alias core export $quiz "event" (core func $event))
  (type $event-type (func
    (param "kind" string) (param "value" string) (param "author" string)
    (param "highlight" bool) (result (tuple string (option string)))))
  (func $on-event (type $event-type)
    (canon lift (core func $event) (memory $memory) (realloc $realloc)))
  (export "on-event" (func $on-event))
)
