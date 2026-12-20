pub fn format_usage(
    cpu_percent: Option<u32>,
    memory_bytes: u64,
    partial: bool,
    shared: bool,
) -> String {
    let memory = if memory_bytes == 0 && partial {
        "unavailable".into()
    } else if memory_bytes >= 1 << 30 {
        format!("{:.1} GiB", memory_bytes as f64 / (1_u64 << 30) as f64)
    } else if memory_bytes > 0 && memory_bytes < 1 << 20 {
        "<1 MiB".into()
    } else {
        format!("{:.0} MiB", memory_bytes as f64 / (1_u64 << 20) as f64)
    };
    let shared = if shared { "Shared · " } else { "" };
    let partial = if partial { "Partial · " } else { "" };
    match cpu_percent {
        Some(cpu) => format!("{partial}{shared}CPU {cpu}% · Memory {memory}"),
        None => format!("{partial}{shared}Memory {memory}"),
    }
}

#[cfg(test)]
mod tests {
    use super::format_usage;

    #[test]
    fn formats_cpu_memory_and_flags() {
        assert_eq!(
            format_usage(Some(42), 64 << 20, false, false),
            "CPU 42% · Memory 64 MiB"
        );
        assert_eq!(
            format_usage(None, 0, true, true),
            "Partial · Shared · Memory unavailable"
        );
        assert_eq!(
            format_usage(Some(12), 3 << 29, false, false),
            "CPU 12% · Memory 1.5 GiB"
        );
    }
}
