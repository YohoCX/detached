use std::time::Duration;

use detached_core::plugins::{self, Plugin};
use gpui::{App, Entity};

use crate::resource::{self, Policy, Resource};

/// Global plugins and `ws`'s own, reloaded on window activation.
pub fn list(cx: &mut App, ws: Option<&str>) -> Entity<Resource<Vec<Plugin>>> {
    let ws = ws.map(str::to_owned);
    let key = format!("plugins:{}", ws.as_deref().unwrap_or_default());
    resource::get(cx, key, || {
        let policy = Policy {
            fresh_for: Some(Duration::from_secs(30)),
            poll: None,
        };
        Resource::new(policy, move |cx| {
            let (core, ws) = (crate::core(cx).clone(), ws.clone());
            move || plugins::list(&core, ws.as_deref())
        })
    })
}
