use std::time::Duration;

use detached_core::adapters::{self, Provider};
use detached_core::limits::Snapshot;
use gpui::{App, Entity};

use crate::resource::{self, On, Policy, Resource};
use crate::settings::Settings;

pub fn get(cx: &mut App) -> Entity<Resource<Snapshot>> {
    resource::get(cx, "limits".into(), || {
        Resource::new(
            Policy {
                fresh_for: Some(Duration::from_secs(60)),
                poll: Some((Duration::from_secs(60), |_| true)),
            },
            |cx| {
                let core = crate::core(cx).clone();
                move || Snapshot::load(&core)
            },
        )
        .on(On::Limits)
    })
}

pub fn supported(provider: &Provider, cx: &App) -> bool {
    let config: adapters::Config = Settings::get(cx).block(adapters::BLOCK).unwrap_or_default();
    config.shows(provider) && super::backend(config.backend(provider)).caps().limits
}
