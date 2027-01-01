# Paired mini apps

`gravity.json` is **Orbit Drop**: Host plays X, Guest plays O; alternate
dropping pieces into a 4×4 board. Three in a row in any direction wins.
`ready.json` is **Ready Lights**: Host and then Guest signal ready.
`switches.json` is **Twin Switches**: take turns flipping switches until
both are lit; a wrong flip returns to the start.
`pixel.json` is **Pixel Together**, a shared turn-based 8×8 whiteboard.
All four are local JSON definitions. iarsee renders the controls and
validates every move.

## Try your own app

1. Copy `switches.json` to a trusted local folder, give it a unique `id`
   and `title`, and edit the lines and choices. No compiler is required.
2. In `/peerapps`, enter the complete path under **Local app · JSON**,
   click **Load**, then **Try on this device**. Play both roles. Close the
   preview before loading edits.
3. Give both participants the same reviewed file through a trusted channel.
   Load it on each computer. Pair in `/peers`, return to `/peerapps`, select
   **Local JSON** and choose **Allow and invite**. The other participant
   reviews the app and chooses **Allow this round**.
4. To change the definition, end the round, increment `version`, and load
   the updated file on both sides. The host uses the copy it loaded;
   changing a file on disk cannot silently replace a running app.

## Host integration

Use `plugins::peer::App::from_bytes(peer::GRAVITY_THREE.as_bytes())` or
`READY_LIGHTS`, `SWITCHES`, or `PIXEL_CANVAS`, or `App::load_selected(path)` only for an explicitly
user-selected local regular file. The app has no imports or IRC access.
The invitation and acceptance bind **all three** `identity()` fields
(`id`, `version`, `fingerprint`) to the `iarsee-play/1` protocol. Fingerprints are
lowercase SHA-256 of the exact definition bytes, including whitespace;
changing any byte requires renewed approval. This is an identifier, not
a publisher signature. The app protocol never downloads a definition.

The inviter generates a fresh random 16-byte ticket. After approval, the
host calls `app.start(local_role, match_id)` with the ticket encoded as
unpadded URL-safe base64. The app inviter plays Host and always moves first.
Render `session.view()` as plain text with its buttons and feed the
button's numeric `action` to `session.act(action)`. Send the returned
bytes over the authenticated encrypted peer channel; deliver the other
participant's event to `session.receive(&bytes)`. The host must bind the
channel to the approved peer and match, enforce its own permissions and
rate limits, and deliver events reliably in order. Discard unsolicited
events and stop the round on disconnect, revocation, invalid event, or
sequence mismatch. `act` advances state immediately, so iarsee applies it
to a copy and commits only when the transport accepts the move. A full
queue permits retry. A disconnected round cannot be resumed.

Definitions are UTF-8 JSON with exactly `format` (currently 1), lowercase
ASCII `id`, nonzero integer `version`, printable ASCII `title`, and
`kind` (`gravity_three`, `ready_lights`, `state_machine`, or `pixel_canvas`). Rules are fixed by the
runtime version; changing an interpreter's semantics requires a new
format/protocol version, even if the definition is unchanged. Definitions
are at most 4096 bytes; events at most 256 bytes. Moves contain only a
match ID, sequence and small numeric action, never arbitrary messages.
Views contain local definition text and generated state, not remote text.
Different runtimes must agree on these semantics in addition to identity.

### Pixel canvas

`App::is_canvas()` identifies this fixed interpreter. Its view is eight
rows of eight ASCII characters in top-to-bottom, left-to-right order:
`.` is empty, `X` belongs to Host, and `O` belongs to Guest. Buttons
0–63 address `y * 8 + x` and have labels `1`–`64`. A player can draw on
an empty pixel or erase their own, but cannot change the other's pixels.
Action 64 passes; action 65 finishes immediately. Each valid action
alternates turns. On finish, the image remains visible and all 66 buttons
are disabled. The common 255-move limit also ends the match; restarting
requires a new approved match. Canvas views intentionally exceed the
four-line and four-button limits of the other app kinds.

### Authoring a state machine

Add `states` only for `state_machine`. It is an array of 1–32 states;
state 0 is the initial state. Each state has `lines` (1–4 nonempty
printable ASCII strings, each at most 48 bytes), `terminal` (boolean),
and `choices`. A nonterminal state has 1–4 choices; a terminal state
has none. Each choice has a printable ASCII `label` of 1–12 bytes and
`next`, the zero-based integer index of an existing state. The order of
choices determines their numeric action indices. A valid choice changes
state and hands the turn to the other player; terminal states end play.
Cycles are allowed, but a match stops after 255 moves to prevent sequence
wraparound. No conditions, variables, imports, arbitrary messages, or
executable code are supported. See `switches.json` for a complete example.

Loading checks that the selected final path is a regular non-symlink file
before opening, then verifies the opened handle is a regular file. This
check cannot eliminate a concurrent path replacement race; choose paths
from a trusted local directory.

The UI must still treat definition titles as untrusted display text.
The caller owns discovery, explicit local selection, approval, resource
lifetime, transport authentication/encryption, replay protection across
matches, and lifecycle. A peer can intentionally send invalid moves or
refuse to continue; this runtime cannot prevent that.
