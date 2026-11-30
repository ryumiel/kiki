use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::logging::SessionEvent;

pub struct SessionLog {
    file: Mutex<File>,
}

impl SessionLog {
    /// Create a new session log file in `dir`.
    ///
    /// Filename: `{timestamp_ms}-{random_hex_4}.jsonl`
    /// If the file already exists (extremely unlikely), a counter suffix is appended.
    pub fn create(dir: &Path) -> io::Result<Self> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let rand_bytes: [u8; 2] = {
            // Use the low bytes of a new UUID as a cheap random source.
            // uuid::Uuid::new_v4() is available via the uuid crate in Cargo.toml.
            let u = uuid::Uuid::new_v4();
            let b = u.as_bytes();
            [b[0], b[1]]
        };
        let rand_hex = hex::encode(rand_bytes);

        let base_name = format!("{timestamp_ms}-{rand_hex}");
        let file = open_unique(dir, &base_name)?;

        Ok(Self {
            file: Mutex::new(file),
        })
    }

    /// A read handle for this owner's current session only.
    #[cfg(target_os = "macos")]
    pub(crate) fn reader(&self) -> io::Result<File> {
        self.file
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .try_clone()
    }

    #[cfg(windows)]
    pub(crate) fn reader(&self) -> io::Result<File> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                ReOpenFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
                FILE_SHARE_WRITE,
            },
        };
        let held = self.file.lock().unwrap_or_else(|p| p.into_inner());
        // SAFETY: held remains open during the call; the returned handle is uniquely owned.
        let handle = unsafe {
            ReOpenFile(
                HANDLE(held.as_raw_handle()),
                0x8000_0000,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                FILE_FLAGS_AND_ATTRIBUTES(0),
            )
        }
        .map_err(io::Error::other)?;
        Ok(unsafe { File::from_raw_handle(handle.0) })
    }

    /// Append a single event as a JSON line.
    pub fn append(&self, event: &SessionEvent) -> io::Result<()> {
        let json = serde_json::to_string(event)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut file = self.file.lock().unwrap_or_else(|p| p.into_inner());
        file.write_all(json.as_bytes())?;
        file.write_all(b"\n")?;
        Ok(())
    }
}

/// Open a history entry without following a final-component link or waiting on a
/// special file. Recheck the actual handle because the entry can change after enumeration.
pub fn open_history_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }

    let file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{GetFileType, FILE_TYPE_DISK},
        };

        // SAFETY: `file` owns an open handle throughout the call.
        if unsafe { GetFileType(HANDLE(file.as_raw_handle())) } != FILE_TYPE_DISK {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "session history entry is not a disk file",
            ));
        }
    }
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session history entry is not a regular file",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "session history entry is a reparse point",
            ));
        }
    }
    Ok(file)
}

/// Open a file with `create_new`, falling back to a counter suffix on collision.
fn open_unique(dir: &Path, base_name: &str) -> io::Result<File> {
    let primary = dir.join(format!("{base_name}.jsonl"));
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&primary)
    {
        Ok(f) => return Ok(f),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }

    // Collision fallback: append counter suffix
    for i in 1u32..=9 {
        let path: PathBuf = dir.join(format!("{base_name}-{i}.jsonl"));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => return Ok(f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("Could not create unique session log file for base name: {base_name}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::SessionEventKind;
    use std::io::BufRead;
    use tempfile::TempDir;

    /// Create an isolated per-test temp dir (auto-removed on drop).
    ///
    /// Bind the return value to a named local; `let _ = ...` drops (and deletes) it immediately.
    fn make_temp_dir() -> TempDir {
        TempDir::with_prefix("kiki-session-log-test-").unwrap()
    }

    #[test]
    fn history_opens_a_regular_file_and_rejects_a_directory() {
        use std::io::Read;

        let dir = make_temp_dir();
        let entry = dir.path().join("history.jsonl");
        std::fs::write(&entry, b"{}\n").unwrap();
        let mut contents = String::new();
        open_history_file(&entry)
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, "{}\n");
        assert!(open_history_file(dir.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn history_does_not_follow_links_or_wait_for_a_fifo_writer() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt, sync::mpsc, time::Duration};

        let dir = make_temp_dir();
        let entry = dir.path().join("history.jsonl");
        std::fs::write(&entry, b"{}\n").unwrap();
        let link = dir.path().join("alias.jsonl");
        std::os::unix::fs::symlink(&entry, &link).unwrap();
        assert!(open_history_file(&link).is_err());

        let fifo = dir.path().join("pipe.jsonl");
        let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is a valid null-terminated path to an unused fixture entry.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (finished, result) = mpsc::channel();
        std::thread::spawn(move || finished.send(open_history_file(&fifo)).unwrap());
        let error = result
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[cfg(windows)]
    #[test]
    fn reader_has_independent_cursor_from_writer() {
        use std::io::{Read, Seek, SeekFrom};
        let dir = make_temp_dir();
        let log = SessionLog::create(dir.path()).unwrap();
        let event = SessionEvent::now(SessionEventKind::Error {
            message: "first".into(),
        });
        log.append(&event).unwrap();
        let mut reader = log.reader().unwrap();
        reader.seek(SeekFrom::Start(0)).unwrap();
        let mut bytes = [0; 1];
        reader.read_exact(&mut bytes).unwrap();
        log.append(&SessionEvent::now(SessionEventKind::Error {
            message: "second".into(),
        }))
        .unwrap();
        reader.seek(SeekFrom::Start(0)).unwrap();
        let mut content = String::new();
        reader.read_to_string(&mut content).unwrap();
        assert_eq!(content.lines().count(), 2);
        assert!(content.contains("first") && content.contains("second"));
    }

    #[test]
    fn append_writes_valid_jsonl_to_temp_file() {
        let dir = make_temp_dir();
        let log = SessionLog::create(dir.path()).unwrap();

        let event = SessionEvent::now(SessionEventKind::ToolExecuted {
            intent: "COMMS.FOO".to_string(),
            executed: true,
            outcome: None,
            blocked_reason: None,
            trace_id: Some("abc123".to_string()),
        });
        log.append(&event).unwrap();

        // Find the file written
        let files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(files.len(), 1, "exactly one file should be created");

        let file = File::open(files[0].path()).unwrap();
        let lines: Vec<String> = io::BufReader::new(file)
            .lines()
            .collect::<io::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(lines.len(), 1);
        let parsed: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert!(parsed.get("timestamp_ms").is_some());
        assert_eq!(parsed["kind"], "ToolExecuted");
    }

    #[test]
    fn append_100_events_produces_100_lines() {
        let dir = make_temp_dir();
        let log = SessionLog::create(dir.path()).unwrap();

        for i in 0..100 {
            let event = SessionEvent::now(SessionEventKind::Error {
                message: format!("error {i}"),
            });
            log.append(&event).unwrap();
        }

        let files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(files.len(), 1);

        let content = std::fs::read_to_string(files[0].path()).unwrap();
        let line_count = content.lines().count();
        assert_eq!(line_count, 100);

        // Verify each line is valid JSON
        for line in content.lines() {
            serde_json::from_str::<serde_json::Value>(line).unwrap();
        }
    }

    #[test]
    fn create_new_uses_suffix_on_collision() {
        let dir = make_temp_dir();

        // Pre-create a file with the primary name we'll try
        let dummy_name = "9999999999999-aabb";
        let primary = dir.path().join(format!("{dummy_name}.jsonl"));
        File::create(&primary).unwrap();

        // open_unique should fall back to -1 suffix
        let file = open_unique(dir.path(), dummy_name).unwrap();
        drop(file);

        assert!(dir.path().join(format!("{dummy_name}-1.jsonl")).exists());
    }
}
