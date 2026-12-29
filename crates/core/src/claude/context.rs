//! How full the context is.

use std::sync::Arc;

use serde_json::json;

use super::{Client, text};
use crate::backend::{ContextPart, Piece, Update};

impl Client {
    /// Asks for it and tells it; `then` runs also when the agent does not know.
    pub(super) fn ask_context(
        &self,
        cost: Option<f64>,
        then: impl FnOnce(&Arc<Self>) + Send + 'static,
    ) {
        self.request(json!({"subtype": "get_context_usage"}), move |c, r| {
            match r {
                Ok(u) => {
                    let parts = u["categories"].as_array().into_iter().flatten();
                    let parts = parts
                        .filter(|p| p["name"] != "Free space")
                        .map(|p| ContextPart {
                            name: text(&p["name"]),
                            tokens: p["tokens"].as_u64().unwrap_or_default(),
                        });
                    c.update(Update::Usage {
                        used: u["totalTokens"].as_u64().unwrap_or_default(),
                        size: u["maxTokens"].as_u64().unwrap_or_default(),
                        cost,
                        parts: parts.collect(),
                    });
                }
                Err(e) => c.lost(&e, Piece::Context),
            }
            then(c);
        });
    }
}
