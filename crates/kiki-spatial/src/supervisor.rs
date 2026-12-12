use super::{wire::*, *};
use std::{
    env,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{atomic::AtomicU32, Arc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE,
        },
        System::Memory::*,
    },
};
const LENGTH: usize = 16 + SIZE + RESPONSE;
struct Mapping(HANDLE, MEMORY_MAPPED_VIEW_ADDRESS);
impl Mapping {
    fn new(key: &str) -> io::Result<Self> {
        let name = HSTRING::from(format!("Local\\KikiSpatial-{key}"));
        // New pagefile-backed section, session scoped. Never adopt an existing section.
        unsafe {
            let h = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                LENGTH as u32,
                &name,
            )
            .map_err(io::Error::other)?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            let p = MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, LENGTH);
            if p.Value.is_null() {
                let e = io::Error::last_os_error();
                let _ = CloseHandle(h);
                return Err(e);
            }
            Ok(Self(h, p))
        }
    }
    fn access<T>(&mut self, f: impl FnOnce(&mut [u8]) -> T) -> Option<T> {
        // Only the first word is atomic. Both peers take it before touching the payload.
        unsafe {
            let lock = &*self.1.Value.cast::<AtomicU32>();
            lock.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
                .ok()?;
            let bytes =
                std::slice::from_raw_parts_mut(self.1.Value.cast::<u8>().add(4), LENGTH - 4);
            let result = f(bytes);
            lock.store(0, Ordering::Release);
            Some(result)
        }
    }
}
impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.1);
            let _ = CloseHandle(self.0);
        }
    }
}
// Queries must observe the producer even during a blocking worker read.
fn matches_epoch(key: &str, epoch: u32) -> bool {
    let name = HSTRING::from(format!("Local\\KikiSpatial-{key}"));
    // Use a separate, scoped view and the same nonblocking mailbox lock.
    unsafe {
        let Ok(h) = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &name) else {
            return false;
        };
        let p = MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, LENGTH);
        if p.Value.is_null() {
            let _ = CloseHandle(h);
            return false;
        }
        Mapping(h, p).access(|b| word(&b[4..]) == epoch) == Some(true)
    }
}
pub(super) fn current(epoch: u32) -> bool {
    enabled()
        && epoch != 0
        && env::var("KIKI_SPATIAL_SESSION").is_ok_and(|key| matches_epoch(&key, epoch))
}

#[test]
fn origin_fence_does_not_need_worker_progress() {
    let key = uuid::Uuid::new_v4().simple().to_string();
    let mut map = Mapping::new(&key).unwrap();
    map.access(|b| b[4..8].copy_from_slice(&1u32.to_le_bytes()))
        .unwrap();
    assert!(matches_epoch(&key, 1));
    map.access(|b| {
        assert!(!matches_epoch(&key, 1));
        b[4..8].copy_from_slice(&2u32.to_le_bytes());
    })
    .unwrap();
    assert!(!matches_epoch(&key, 1));
    assert!(matches_epoch(&key, 2));
}

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Config {
    python: String,
    script: String,
    model: String,
    provider: String,
}
pub struct Owner(Arc<AtomicBool>, Option<thread::JoinHandle<()>>);
impl Drop for Owner {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        if let Some(h) = self.1.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}
pub fn start() -> Option<Owner> {
    let key = env::var("KIKI_SPATIAL_SESSION").ok()?;
    if key.len() != 32 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let cfg = Config {
        python: env::var("KIKI_SPATIAL_PYTHON").ok()?,
        script: env::var("KIKI_SPATIAL_WORKER").ok()?,
        model: env::var("KIKI_SPATIAL_MODEL").ok()?,
        provider: env::var("KIKI_SPATIAL_PROVIDER").unwrap_or("CPUExecutionProvider".into()),
    };
    if [&cfg.python, &cfg.script, &cfg.model]
        .iter()
        .any(|p| !std::path::Path::new(p).is_absolute() || !std::path::Path::new(p).is_file())
    {
        return None;
    }
    let flag = Arc::new(AtomicBool::new(false));
    let stop = flag.clone();
    let h = thread::Builder::new()
        .name("spatial".into())
        .spawn(move || {
            let mut map = match Mapping::new(&key) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!(
                        "Kiki Spatial could not create the session mapping ({})",
                        err.kind()
                    );
                    return;
                }
            };
            ENABLED.store(true, Ordering::Release);
            while !stop.load(Ordering::Acquire) {
                if let Err(err) = run(&mut map, &cfg, &stop) {
                    if !stop.load(Ordering::Acquire) {
                        eprintln!("Kiki Spatial worker unavailable ({}), retrying", err.kind());
                    }
                }
                if let Ok(mut s) = SCENE.lock() {
                    s.reset()
                }
                map.access(|b| b[12 + SIZE..].fill(0));
                if !stop.load(Ordering::Acquire) {
                    thread::park_timeout(Duration::from_secs(2));
                }
            }
            ENABLED.store(false, Ordering::Release);
        })
        .ok()?;
    Some(Owner(flag, Some(h)))
}
fn connect(cfg: &Config, stop: &AtomicBool) -> io::Result<(Worker, TcpStream)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let mut child = Worker(
        Command::new(&cfg.python)
            .arg(&cfg.script)
            .arg(&cfg.model)
            .arg("--provider")
            .arg(&cfg.provider)
            .env_remove("KIKI_SPATIAL_SESSION")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?,
    );
    writeln!(
        child.0.stdin.take().unwrap(),
        "{} {}",
        listener.local_addr()?.port(),
        nonce
    )?;
    let start = Instant::now();
    while !stop.load(Ordering::Acquire)
        && start.elapsed() < Duration::from_secs(30)
        && child.0.try_wait()?.is_none()
    {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_millis(250)))?;
                let mut echo = [0; 32];
                if stream.read_exact(&mut echo).is_ok() && echo == nonce.as_bytes() {
                    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                    stream.set_write_timeout(Some(Duration::from_millis(400)))?;
                    return Ok((child, stream));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::park_timeout(Duration::from_millis(20))
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}
fn run(map: &mut Mapping, cfg: &Config, stop: &AtomicBool) -> io::Result<()> {
    let (mut child, mut stream) = connect(cfg, stop)?;
    let mut frame = vec![0; SIZE];
    let mut reply = [0; RESPONSE];
    let mut epoch = 0;
    while !stop.load(Ordering::Acquire) && child.0.try_wait()?.is_none() {
        let ready = map.access(|b| {
            let e = word(&b[4..]);
            if epoch != e {
                epoch = e;
                SCENE.lock().unwrap().reset();
                b[12 + SIZE..].fill(0);
            }
            if word(b) != 1 {
                return false;
            }
            b[..4].fill(0);
            frame.copy_from_slice(&b[12..12 + SIZE]);
            valid(&frame, now()) && word(&frame[4..]) == epoch
        });
        if ready != Some(true) {
            thread::park_timeout(Duration::from_millis(5));
            continue;
        }
        stream.write_all(&frame)?;
        stream.read_exact(&mut reply)?;
        map.access(|b| {
            if epoch == word(&b[4..]) && SCENE.lock().unwrap().apply(&frame, &reply, now()) {
                b[12 + SIZE..].copy_from_slice(&reply);
            } else {
                b[12 + SIZE..].fill(0);
            }
        });
    }
    Ok(())
}
