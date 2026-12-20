use std::path::PathBuf;
use std::sync::OnceLock;

pub fn fake() -> PathBuf {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| super::bin("detached-fakes", "fake_codex"))
        .clone()
}
