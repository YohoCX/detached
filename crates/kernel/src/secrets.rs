use std::path::Path;
use std::time::Duration;

use detached_core::secrets::{self, Profiles};
use gpui::{App, Entity};

use crate::resource::{self, Policy, Resource};

pub fn overrides(cx: &mut App, checkout: &str) -> Entity<Resource<[Profiles; 2]>> {
    let checkout = checkout.to_owned();
    resource::get(cx, format!("env-overrides:{checkout}"), || {
        Resource::new(
            Policy {
                fresh_for: Some(Duration::from_secs(30)),
                poll: None,
            },
            move |cx| {
                let core = crate::core(cx).clone();
                let checkout = checkout.clone();
                move || secrets::overrides(&core, Path::new(&checkout))
            },
        )
    })
}
