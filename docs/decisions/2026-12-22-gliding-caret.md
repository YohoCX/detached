# One gliding caret everywhere

Decided 2026-12-22 by the owner, who likes it in their terminal app.

- Text fields, the editor, the chat and the terminal share one caret: a bar of 2 px with round ends that glides to its
  new place in about 90 ms and fades instead of blinking.
- It never lags behind typing, and it does not fly over a jump, a scroll or a change of field.
- With Reduce Motion it is an ordinary caret. A program in the terminal still sets the cursor's shape and visibility.
- It is drawn by the kit over `gpui-base`, whose own caret is made almost transparent, since a fully transparent one
  counts as unset. The kit starts with a proof of this in all three places.

Rejected: patching `gpui-base` (the kit is pinned and never patched); gliding only in the terminal.
