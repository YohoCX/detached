# Agent text never makes Detached fetch

2026-11-16, accepted with the agent host and Council plans. Recorded 2026-12-07.

- Markdown from an agent (chat feed, Council cards, transcripts, outcomes) renders in an agent
  mode (`Links::Agent`) that never loads an image over the network, whatever the scheme. Inline
  and reference images and raw `<img>` render as links.
- Only a file the owner opened loads remote images.
- Why: a model reading hostile text can be steered into writing an image URL that carries data
  out; rendering it would make Detached the channel.

Rejected: loading `https:` images in agent text as in the owner's files.
