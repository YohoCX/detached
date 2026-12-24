# A file opens for reading

**Decided 2026-12-24 by the owner; in 0.11.2.**

A file in a tab has two states, `Read | Edit`, chosen in its head. It opens in Read: selecting, copying, searching and
running work, typing changes nothing. Edit is as before; a saved draft and a file just created open there.

**Why.** Files are mostly read here, since agents write them. An editor that is always live takes a stray key for a
change, and the file is marked as changed.

**With it.** A file is changed when its text differs from the disk's, not when something was typed. A plugin may give a
file as cards with fields ([the form](../plugins/README.md)); Read shows them, Edit the source.

**Rejected.** Reading as a mode of the whole app: one reads one file while editing another. Editing that begins by a
letter typed in Read: that is the stray key again.
