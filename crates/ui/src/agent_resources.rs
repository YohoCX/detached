use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div,
};
use kernel::session::resources::Usage;

use super::{text, theme};

pub fn format_usage(usage: &Usage) -> String {
    let bytes = usage.process.memory_bytes;
    let memory = if bytes == 0 && usage.process.partial {
        "unavailable".into()
    } else if bytes >= 1 << 30 {
        format!("{:.1} GiB", bytes as f64 / (1_u64 << 30) as f64)
    } else if bytes > 0 && bytes < 1 << 20 {
        "<1 MiB".into()
    } else {
        format!("{:.0} MiB", bytes as f64 / (1_u64 << 20) as f64)
    };
    let shared = if usage.shared { "Shared · " } else { "" };
    let partial = if usage.process.partial {
        "Partial · "
    } else {
        ""
    };
    match usage.process.cpu_percent {
        Some(cpu) => format!("{partial}{shared}CPU {cpu}% · Memory {memory}"),
        None => format!("{partial}{shared}Memory {memory}"),
    }
}

pub fn agent_resources_label(usage: Usage) -> String {
    format_usage(&usage)
}

fn agent_resources(id: impl Into<ElementId>, usage: Usage, cx: &App) -> impl IntoElement {
    let label = format_usage(&usage);
    let tip = match (usage.shared, usage.process.partial) {
        (true, true) => {
            "Shared adapter process tree · Some processes or CPU counters were unavailable"
        }
        (false, true) => "Agent process tree · Some processes or CPU counters were unavailable",
        (true, false) => "Shared adapter process tree · 100% CPU equals one core",
        (false, false) => "Agent process tree · 100% CPU equals one core",
    };
    let tip = format!("{label}\n{tip}");
    div()
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .min_w_0()
        .truncate()
        .font_family(theme::mono(cx))
        .text_size(text::label())
        .text_color(theme::theme(cx).muted)
        .child(label)
}

/// Fixed 1-line slot so live cards keep their height before the first resource sample arrives.
pub fn agent_resources_slot(
    id: impl Into<ElementId>,
    usage: Option<Usage>,
    cx: &App,
) -> impl IntoElement {
    div()
        .h(theme::rail::resource_line())
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .children(usage.map(|u| agent_resources(id, u, cx)))
}

#[cfg(test)]
mod tests {
    use detached_core::os::ProcessUsage;
    use kernel::session::resources::Usage;

    use super::agent_resources_label;

    #[test]
    fn formats_cpu_memory_and_flags() {
        let usage = Usage {
            process: ProcessUsage {
                cpu_percent: Some(42),
                memory_bytes: 64 << 20,
                partial: false,
            },
            shared: false,
        };
        assert_eq!(agent_resources_label(usage), "CPU 42% · Memory 64 MiB");

        let partial_shared = Usage {
            process: ProcessUsage {
                cpu_percent: None,
                memory_bytes: 0,
                partial: true,
            },
            shared: true,
        };
        assert_eq!(
            agent_resources_label(partial_shared),
            "Partial · Shared · Memory unavailable"
        );

        let gib = Usage {
            process: ProcessUsage {
                cpu_percent: Some(12),
                memory_bytes: 3 << 29,
                partial: false,
            },
            shared: false,
        };
        assert_eq!(agent_resources_label(gib), "CPU 12% · Memory 1.5 GiB");
    }
}
