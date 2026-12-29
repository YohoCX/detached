//! What fills the context, as the CLI counts it.

use serde_json::Value;

use super::{Client, text};
use crate::backend::{ContextPart, Update};

impl Client {
    /// Takes the usage asked for at the end of turn `end_id`, unless another turn began since.
    pub(super) fn context(&self, usage: &Value, end_id: u64, cost: Option<f64>) {
        let st = self.state.lock().unwrap();
        if st.busy || st.ends != end_id {
            return;
        }
        drop(st);
        let parts = usage["categories"].as_array().into_iter().flatten();
        let parts = parts
            .filter(|p| p["name"] != "Free space")
            .map(|p| ContextPart {
                name: text(&p["name"]),
                tokens: p["tokens"].as_u64().unwrap_or_default(),
            });
        self.update(Update::Usage {
            used: usage["totalTokens"].as_u64().unwrap_or_default(),
            size: usage["maxTokens"].as_u64().unwrap_or_default(),
            cost,
            parts: parts.collect(),
        });
    }
}
