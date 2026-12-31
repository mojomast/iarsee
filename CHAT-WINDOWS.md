# Detached chat windows

Select a channel or private conversation and run `/detach` or choose **Chat → Open in new window**. The new window shows the conversation and network in its title. Press Enter or **Send** for a single message or `/me` action. Use the main composer for other commands, aliases and long messages.

Multiple detached windows can show the same or different conversations. Each has independent typing and scrolling; the transcript updates in all views. The native title bar and resize borders work across monitors. Closing a detached window leaves the main conversation open. Closing the main window closes its detached windows. Detached windows are session-only and aren't part of workspace restore.

A disconnected or departed live channel remains readable and retains its draft. A conversation closed in the main UI, or a connection explicitly replaced in its slot, leaves its detached window inactive; detach again from the current conversation to resume.

![An independent #lounge window with its own draft](docs/screenshots/detached.png)

## Windows smoke test

1. In the Lab, select `#lounge`, type a draft in the main window, and choose **Chat → Open in new window**. Type a distinct draft in the detached composer. Verify that each field retains its own text. Also verify `/detach` opens the selected conversation from an empty main composer.
2. Detach a second conversation and another copy of the first. Change the main selection. Send a message in one window and a `/me` action in another. Check their destinations and the main draft. `/join #elsewhere` should produce a local error and leave the draft intact.
3. Scroll one copy back through a long transcript and send or receive messages in that conversation. Verify the scrolled window holds its place, while a copy at the end follows new messages. Use the jump-to-latest control to resume following. Resize the window, drag it to another monitor, and change the theme and pixel chat appearance in the main window while the detached windows stay open.
4. On a test IRC server, repeat with a joined channel and a private query. Detach identically named channels on two networks and verify sends go only to the expected network. Part or get kicked while a detached draft is present; verify it cannot send until rejoined. Disconnect or explicitly replace a connection and verify the old window cannot send to its replacement, even if its endpoint and channel match.
5. Use `/close` on a conversation in the main window, then reopen it. Verify the old detached window remains inactive and a fresh detach works. Close one detached window and verify others and the main window still work; close the main window and verify the remaining detached windows and process exit.

Run `cargo test --locked chat_window::tests` for the binding regression test.
