use serde_json::{Value, json};

use crate::backend::{self, Part, Prompt};

/// The line that says it to the CLI; `id` marks one said into a turn that goes on.
pub(super) fn frame(prompt: &Prompt, id: Option<String>) -> Value {
    let message = json!({"role": "user", "content": content(prompt)});
    let mut frame = json!({"type": "user", "message": message, "parent_tool_use_id": null});
    if let Some(id) = id {
        frame["uuid"] = json!(id);
    }
    frame
}

/// A prompt's content: its text alone as a string, else blocks.
pub(super) fn content(prompt: &Prompt) -> Value {
    if prompt.parts.is_empty() {
        return json!(prompt.text);
    }
    let text = |t: &str| json!({"type": "text", "text": t});
    let mut blocks = vec![text(&prompt.text)];
    blocks.retain(|_| !prompt.text.is_empty());
    for (i, part) in prompt.parts.iter().enumerate() {
        blocks.extend(prompt.label(i).map(|l| text(&l)));
        blocks.push(match part {
            Part::Image { mime, data } => json!({"type": "image", "source": {
                "type": "base64", "media_type": mime, "data": backend::base64(data)}}),
            file => text(&file.as_text().unwrap_or_default()),
        });
    }
    json!(blocks)
}
