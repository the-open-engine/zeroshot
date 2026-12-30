//! Shipped CLI entrypoint.

fn main() {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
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
