use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Initialize the logging backend for the application.
///
/// Respects `RUST_LOG` env var for filtering. Defaults to `info` level.
/// Format: `TIMESTAMP [LEVEL] [module::path] message`
///
/// Called once by each binary entry point (Tauri launcher, headless CLI).
pub fn init_logging() {
    let mut logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    let open_error =
        crate::paths::AppPaths::log_directory_override().and_then(|dir| match create_log(&dir) {
            Ok(file) => {
                logger.target(env_logger::Target::Pipe(Box::new(DiagnosticOutput(file))));
                None
            }
            Err(error) => Some((dir, error)),
        });
    logger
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
    if let Some((dir, error)) = open_error {
        log::warn!("Could not open the Kiki diagnostic log in {dir:?}: {error}");
    }
}

fn create_log(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(format!("kiki-{}.log", uuid::Uuid::new_v4())))
}

struct DiagnosticOutput(File);

impl Write for DiagnosticOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = io::stderr().write_all(bytes);
        self.0.write_all(bytes)?;
        result.map(|()| bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = io::stderr().flush();
        self.0.flush()?;
        result
    }
}
