fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        detached_core::proc::run_agent_leash();
        let mut args = std::env::args_os().skip(1);
        if args.next().is_some_and(|arg| arg == "--host") {
            host(args);
        }
    }
}

/// An app that says `ready` and starts the agent named by `args` once its stdin ends.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn host(mut args: impl Iterator<Item = std::ffi::OsString>) {
    use detached_core::proc::{Proc, Spec, env};

    println!("ready");
    std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap();
    let spec = Spec {
        program: args.next().unwrap().into(),
        args: args.collect(),
        cwd: std::env::temp_dir(),
        env: env(&[], |k| std::env::var_os(k)),
        temporary_dir: None,
    };
    let mut agent = Proc::spawn_guarded(&spec, None).unwrap();
    std::io::copy(&mut agent.stdout.take().unwrap(), &mut std::io::stdout()).unwrap();
}
