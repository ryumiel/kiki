use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

#[link(name = "advapi32")]
unsafe extern "system" {
    fn GetUserNameW(buffer: *mut u16, size: *mut u32) -> i32;
}

pub fn windows_user() -> io::Result<String> {
    let mut buffer = [0u16; 257];
    let mut size = buffer.len() as u32;
    // SAFETY: the output buffer is writable and size is its length.
    if unsafe { GetUserNameW(buffer.as_mut_ptr(), &mut size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(String::from_utf16_lossy(&buffer[..size as usize - 1]))
}

fn main() -> io::Result<()> {
    let mut arguments = std::env::args().skip(1);
    let receipt = PathBuf::from(arguments.next().expect("receipt path"));
    let release = arguments.next().expect("release path");
    let code = arguments
        .next()
        .expect("exit code")
        .parse()
        .expect("integer");
    let mut observation = vec![windows_user()?];
    observation.extend(arguments);
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(receipt.with_extension("starts"))?
        .write_all(b"1")?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&receipt)?
        .write_all(observation.join("\0").as_bytes())?;
    if !release.is_empty() {
        let limit = Instant::now() + Duration::from_secs(15);
        while !Path::new(&release).exists() {
            assert!(Instant::now() < limit, "probe release was not signaled");
            thread::sleep(Duration::from_millis(10));
        }
    }
    fs::write(receipt.with_extension("finished"), [])?;
    std::process::exit(code);
}
