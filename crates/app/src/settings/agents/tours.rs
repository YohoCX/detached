//! What the tour says of an agent as it comes to Detached.

use detached_core::adapters::PROVIDERS;
use gpui_kit::App;

pub(in crate::settings) fn register_tours(
    cx: &mut App,
    prepare_quota: crate::tour::Prepare,
    prepare_enable: crate::tour::Prepare,
) {
    for provider in PROVIDERS {
        let (Some(tour), Some(target)) = (provider.usage_tour, provider.name_anchor) else {
            continue;
        };
        crate::tour::register_guide(
            cx,
            crate::tour::Guide {
                id: tour.id,
                since: tour.since,
                welcome: false,
                order: 60,
                title: tour.title,
                steps: vec![
                    crate::tour::Step {
                        target: "settings.usage",
                        title: tour.title,
                        body: tour.quota_body,
                        chord: None,
                        prepare: Some(prepare_quota),
                    },
                    crate::tour::Step {
                        target,
                        title: tour.enable_title,
                        body: tour.enable_body,
                        chord: None,
                        prepare: Some(prepare_enable),
                    },
                ],
            },
        );
    }
}
