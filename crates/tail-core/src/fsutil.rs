//! File access that never gets in the way of the log writer.

use std::fs::File;
use std::io;
use std::path::Path;

/// Volume serial number + file index: identifies a file independent of its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    pub volume: u32,
    pub index: u64,
}

impl FileId {
    /// Some file systems (certain network shares) report zero.
    pub fn is_reliable(&self) -> bool {
        self.index != 0
    }
}

/// Opens for reading while allowing others to write, rename, truncate and delete.
pub fn open_shared(path: &Path) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
        o.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    o.open(path)
}

/// Identity of an open file.
pub fn file_id(f: &File) -> Option<FileId> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) };
        if ok == 0 {
            return None;
        }
        Some(FileId {
            volume: info.dwVolumeSerialNumber,
            index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        })
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::MetadataExt;
        let m = f.metadata().ok()?;
        Some(FileId { volume: m.dev() as u32, index: m.ino() })
    }
}

/// Identity of whatever file currently has this name, without read access.
pub fn path_id(path: &Path) -> io::Result<FileId> {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        o.access_mode(FILE_READ_ATTRIBUTES).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    #[cfg(not(windows))]
    o.read(true);
    let f = o.open(path)?;
    file_id(&f).ok_or_else(|| io::Error::other("file identity unavailable"))
}

/// Positioned read that fills as much of `buf` as is available.
pub fn read_at(f: &File, mut off: u64, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        #[cfg(windows)]
        let n = {
            use std::os::windows::fs::FileExt;
            f.seek_read(&mut buf[done..], off)
        };
        #[cfg(not(windows))]
        let n = {
            use std::os::unix::fs::FileExt;
            f.read_at(&mut buf[done..], off)
        };
        match n {
            Ok(0) => break,
            Ok(n) => {
                done += n;
                off += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // Reading at/after EOF on Windows returns ERROR_HANDLE_EOF (38).
            Err(e) if e.raw_os_error() == Some(38) => break,
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}
