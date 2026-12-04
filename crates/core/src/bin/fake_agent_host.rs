fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    detached_core::proc::run_agent_leash();
}
