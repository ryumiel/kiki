use std::{
    env, fs,
    process::{self, Command},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

fn main() {
    let real = env::var_os("KIKI_LINKER_REAL").expect("missing original linker");
    let args: Vec<_> = env::args_os().skip(1).collect();
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before epoch");
    let timer = Instant::now();
    let result = Command::new(real).args(&args).status();
    let elapsed = timer.elapsed().as_secs_f64() * 1000.0;
    // cc is also used for discovery and compile-only commands. Record its
    // complete driver invocation only when it produces a linked output.
    let driver = env::var("KIKI_LINKER_KIND").as_deref() == Ok("driver");
    let links = !driver
        || (args.iter().any(|arg| arg == "-o")
            && !args
                .iter()
                .any(|arg| arg == "-c" || arg == "-S" || arg == "-E"));
    let exit_code = match result {
        Ok(status) => status.code().unwrap_or_else(|| signal_exit_code(&status)),
        Err(error) => {
            eprintln!("could not launch original linker: {error}");
            1
        }
    };
    if let (true, Some(directory)) = (links, env::var_os("KIKI_LINKER_RECORDS")) {
        let file = std::path::PathBuf::from(directory).join(format!(
            "{}-{}.json",
            started.as_nanos(),
            process::id()
        ));
        #[cfg(track_linker_toolchain)]
        let identity = concat!(
            ",\"toolchainSha256\":\"",
            env!("KIKI_LINKER_TOOLCHAIN"),
            "\""
        );
        #[cfg(not(track_linker_toolchain))]
        let identity = "";
        let record = format!(
            "{{\"startedUnixMs\":{},\"elapsedMs\":{elapsed:.3},\"exitCode\":{exit_code}{identity}}}\n",
            started.as_millis(),
        );
        if let Err(error) = fs::write(file, record) {
            eprintln!("linker timing record failed: {error}");
        }
    }
    process::exit(exit_code);
}

#[cfg(unix)]
fn signal_exit_code(status: &process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    128 + status.signal().unwrap_or(0)
}

#[cfg(not(unix))]
fn signal_exit_code(_status: &process::ExitStatus) -> i32 {
    1
}
