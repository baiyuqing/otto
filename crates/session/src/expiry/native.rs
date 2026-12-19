//! The small POSIX gap in `fsops`: no-follow stat and empty-only rmdir.

#![allow(unsafe_code)]

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fsops::Dir;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Kind {
    File,
    Directory,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Stamp {
    pub(super) kind: Kind,
    pub(super) device: u64,
    inode: u64,
    pub(super) links: u64,
    size: i64,
    pub(super) modified: SystemTime,
    changed: (i64, i64),
}

pub(super) fn lock_dir(dir: &Dir, exclusive: bool) -> io::Result<()> {
    let mode = if exclusive {
        libc::LOCK_EX
    } else {
        libc::LOCK_SH
    };
    // SAFETY: dir owns this descriptor for the duration of the call.
    if unsafe { libc::flock(dir.fd(), mode | libc::LOCK_NB) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Stamp {
    pub(super) fn matches_metadata(self, metadata: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.device == metadata.dev() && self.inode == metadata.ino()
    }
    pub(super) fn same_identity(self, other: Self) -> bool {
        (self.kind, self.device, self.inode) == (other.kind, other.device, other.inode)
    }
}

fn stamp(stat: libc::stat) -> io::Result<Stamp> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid filesystem timestamp");
    let seconds = Duration::from_secs(stat.st_mtime.unsigned_abs());
    let nanos = u32::try_from(stat.st_mtime_nsec).map_err(|_| invalid())?;
    if nanos >= 1_000_000_000 {
        return Err(invalid());
    }
    let modified = if stat.st_mtime < 0 {
        UNIX_EPOCH.checked_sub(seconds)
    } else {
        UNIX_EPOCH.checked_add(seconds)
    }
    .and_then(|base| base.checked_add(Duration::from_nanos(u64::from(nanos))))
    .ok_or_else(invalid)?;
    Ok(Stamp {
        kind: match stat.st_mode & libc::S_IFMT {
            libc::S_IFREG => Kind::File,
            libc::S_IFDIR => Kind::Directory,
            _ => Kind::Other,
        },
        device: stat.st_dev as u64,
        inode: stat.st_ino,
        links: u64::from(stat.st_nlink),
        size: stat.st_size,
        modified,
        changed: (stat.st_ctime, stat.st_ctime_nsec),
    })
}

fn component(name: &str) -> io::Result<CString> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected one path component",
        ));
    }
    CString::new(name).map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))
}

pub(super) fn stamp_at(dir: &Dir, name: &str) -> io::Result<Stamp> {
    let name = component(name)?;
    let mut out = MaybeUninit::uninit();
    // SAFETY: the descriptor and NUL-terminated name stay live; success initializes out.
    let rc = unsafe {
        libc::fstatat(
            dir.fd(),
            name.as_ptr(),
            out.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat succeeded.
    stamp(unsafe { out.assume_init() })
}

fn stamp_fd(fd: libc::c_int) -> io::Result<Stamp> {
    let mut out = MaybeUninit::uninit();
    // SAFETY: callers keep the descriptor live; success initializes out.
    if unsafe { libc::fstat(fd, out.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat succeeded.
    stamp(unsafe { out.assume_init() })
}

pub(super) fn stamp_dir(dir: &Dir) -> io::Result<Stamp> {
    stamp_fd(dir.fd())
}

pub(super) fn stamp_file(file: &File) -> io::Result<Stamp> {
    stamp_fd(file.as_raw_fd())
}

pub(super) fn lock_journal(file: &File, exclusive: bool) -> io::Result<()> {
    // Same flock as JournalFile::lock_exclusive, but without its retry grace.
    // SAFETY: the borrowed file remains live through the call.
    if unsafe {
        libc::flock(
            file.as_raw_fd(),
            (if exclusive {
                libc::LOCK_EX
            } else {
                libc::LOCK_SH
            }) | libc::LOCK_NB,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn remove_empty_directory(dir: &Dir, name: &str) -> io::Result<()> {
    let name = component(name)?;
    // SAFETY: the descriptor and NUL-terminated single component stay live.
    if unsafe { libc::unlinkat(dir.fd(), name.as_ptr(), libc::AT_REMOVEDIR) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
