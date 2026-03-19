/// Initialize the logging backend for the application.
///
/// Respects `RUST_LOG` env var for filtering. Defaults to `info` level.
/// Format: `TIMESTAMP [LEVEL] [module::path] message`
///
/// Called once by each binary entry point (Tauri launcher, headless CLI).
pub fn init_logging() {
    use std::io::Write;

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format(|buf, record| {
            let ts = buf.timestamp_seconds();
            writeln!(
                buf,
                "{} [{}] [{}] {}",
                ts,
                record.level(),
                record.module_path().unwrap_or("unknown"),
                record.args()
            )
        })
        .init();
}
