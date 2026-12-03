use std::{
    ffi::OsString,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    core::{HRESULT, PWSTR},
    Win32::{
        Foundation::{ERROR_NO_MORE_FILES, HANDLE, WAIT_OBJECT_0},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                PROCESS_TERMINATE,
            },
        },
    },
};

pub(super) fn staged_rio(path: &Path) -> io::Result<usize> {
    let image = path.canonicalize()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut retired = 0;
    loop {
        let processes = owned_processes(&image)?;
        if processes.is_empty() {
            return Ok(retired);
        }
        for process in processes {
            retire(&process, deadline)?;
            retired += 1;
        }
        // A Go launcher could have created its detached child while the
        // previous snapshot was being collected. Recheck after launcher exit.
        if Instant::now() >= deadline {
            return Err(io::Error::other("staged Rio processes did not exit"));
        }
    }
}

fn owned_processes(image: &Path) -> io::Result<Vec<OwnedHandle>> {
    let filename = image
        .file_name()
        .ok_or_else(|| io::Error::other("staged Rio image has no filename"))?;
    // SAFETY: a successful snapshot call returns a unique handle to close.
    let snapshot =
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(io::Error::other)?;
    // SAFETY: ownership of the newly opened snapshot transfers to OwnedHandle.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.0) };
    let raw = HANDLE(snapshot.as_raw_handle());
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut processes = Vec::new();
    // SAFETY: the entry has its required size and the snapshot remains owned.
    unsafe { Process32FirstW(raw, &mut entry) }.map_err(io::Error::other)?;
    loop {
        let len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        if OsString::from_wide(&entry.szExeFile[..len]).eq_ignore_ascii_case(filename) {
            processes.extend(open_owned_process(entry.th32ProcessID, image));
        }
        // SAFETY: the same live snapshot and sized writable entry remain valid.
        match unsafe { Process32NextW(raw, &mut entry) } {
            Ok(()) => {}
            Err(error) if error.code() == HRESULT::from_win32(ERROR_NO_MORE_FILES.0) => {
                return Ok(processes);
            }
            Err(error) => return Err(io::Error::other(error)),
        }
    }
}

fn open_owned_process(pid: u32, expected_image: &Path) -> Option<OwnedHandle> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    // SAFETY: a successful open returns a unique handle for this process.
    let raw = unsafe { OpenProcess(access, false, pid) }.ok()?;
    // SAFETY: the process handle has not been moved or closed.
    let process = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let mut buffer = vec![0; 32_768];
    let mut len = buffer.len() as u32;
    // SAFETY: raw remains owned and the buffer capacity is supplied to Windows.
    unsafe {
        QueryFullProcessImageNameW(
            raw,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let actual = PathBuf::from(OsString::from_wide(&buffer[..len as usize]))
        .canonicalize()
        .ok()?;
    // Compare the exact fixture image on the same handle used for termination.
    actual
        .as_os_str()
        .eq_ignore_ascii_case(expected_image.as_os_str())
        .then_some(process)
}

fn retire(process: &OwnedHandle, deadline: Instant) -> io::Result<()> {
    let raw = HANDLE(process.as_raw_handle());
    // SAFETY: the retained handle was verified against this fixture's image.
    let requested = unsafe { TerminateProcess(raw, 1) };
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as u32;
    // SAFETY: the same handle remains live while Windows waits for termination.
    if unsafe { WaitForSingleObject(raw, remaining) } == WAIT_OBJECT_0 {
        return Ok(());
    }
    requested.map_err(io::Error::other)?;
    Err(io::Error::other(
        "staged Rio did not exit after termination",
    ))
}
