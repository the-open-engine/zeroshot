//! Shipped CLI entrypoint.

fn main() {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(unix)]
    if let [flag, descriptor, arguments @ ..] = arguments.as_slice()
        && flag == "__registered-cli"
    {
        match zeroshot_engine::native_v2_cli::run_registered_cli(
            std::path::Path::new(descriptor),
            arguments,
        ) {
            Ok(status) => std::process::exit(status.code().unwrap_or(1)),
            Err(_) => {
                eprintln!("Platform CLI bootstrap unavailable");
                std::process::exit(1);
            }
        }
    }
    if arguments
        .first()
        .is_some_and(|arg| arg == "__active-memory-hook")
    {
        if let [_, capability] = arguments.as_slice() {
            // This hot path avoids starting Tokio's worker pool for each tool signal.
            let _ = zeroshot_engine::native_v2_cli::run_active_memory_hook(std::path::Path::new(
                capability,
            ));
        }
        return;
    }
    main_runtime();
}

fn main_runtime() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed building the Runtime");
    if !zeroshot_engine::native_v2_cli::run_process(&runtime) {
        std::process::exit(1);
    }
}
