use super::MailboxError;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::ErrorKind,
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

pub(super) struct Directory {
    path: PathBuf,
    uid: u32,
}

impl Directory {
    pub(super) fn open(path: &Path, create: bool) -> Result<Self, MailboxError> {
        let parent = path.parent().ok_or(MailboxError::UnsafePath)?;
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(MailboxError::UnsafePath);
        }
        // SAFETY: geteuid takes no arguments and cannot fail.
        let uid = unsafe { libc::geteuid() };
        // A sticky shared directory (e.g. /tmp) protects a child owned by this
        // user. A non-sticky writable ancestor would allow directory replacement.
        for ancestor in parent.ancestors() {
            let meta = fs::symlink_metadata(ancestor)?;
            if !meta.is_dir()
                || (meta.uid() != 0 && meta.uid() != uid)
                || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
            {
                return Err(MailboxError::UnsafePath);
            }
        }
        let parent_dir = File::open(parent)?;
        local_filesystem(&parent_dir)?;
        if create {
            match DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => (),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => (),
                Err(err) => return Err(err.into()),
            }
        }
        let meta = fs::symlink_metadata(path).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                MailboxError::NotInitialized
            } else {
                MailboxError::UnsafePath
            }
        })?;
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
            return Err(MailboxError::UnsafePath);
        }
        checked_acl(path)?;
        local_filesystem(&File::open(path)?)?;
        Ok(Self {
            path: path.to_owned(),
            uid,
        })
    }

    pub(super) fn database(&self, name: &str, create: bool) -> Result<PathBuf, MailboxError> {
        let path = self.path.join(name);
        if create {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path)
            {
                Ok(_) => (),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => (),
                Err(err) => return Err(err.into()),
            }
        }
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let candidate = self.path.join(format!("{name}{suffix}"));
            match fs::symlink_metadata(&candidate) {
                Ok(meta) => {
                    if !meta.is_file()
                        || meta.nlink() != 1
                        || meta.uid() != self.uid
                        || meta.mode() & 0o077 != 0
                    {
                        return Err(MailboxError::UnsafePath);
                    }
                    checked_acl(&candidate)?;
                }
                Err(err) if err.kind() == ErrorKind::NotFound && !suffix.is_empty() => (),
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    return Err(MailboxError::NotInitialized);
                }
                Err(err) => return Err(err.into()),
            }
        }
        Ok(path)
    }
}

fn local_filesystem(dir: &File) -> Result<(), MailboxError> {
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the directory is open and fstatfs initializes stat on success.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(MailboxError::UnsafePath);
    }
    let stat = unsafe { stat.assume_init() };
    #[cfg(target_os = "linux")]
    let local = matches!(
        stat.f_type,
        libc::EXT4_SUPER_MAGIC
            | libc::TMPFS_MAGIC
            | libc::BTRFS_SUPER_MAGIC
            | libc::XFS_SUPER_MAGIC
            | libc::F2FS_SUPER_MAGIC
            | libc::OVERLAYFS_SUPER_MAGIC
            | 0x2fc12fc1 /* ZFS */
    );
    #[cfg(target_os = "macos")]
    let local = stat.f_flags & libc::MNT_LOCAL as u32 != 0;
    if local {
        Ok(())
    } else {
        Err(MailboxError::UnsafePath)
    }
}

#[cfg(target_os = "linux")]
fn checked_acl(_: &Path) -> Result<(), MailboxError> {
    // Linux reflects the effective POSIX ACL mask in the group mode bits.
    Ok(())
}

#[cfg(target_os = "macos")]
fn checked_acl(path: &Path) -> Result<(), MailboxError> {
    use std::{
        ffi::{CString, c_void},
        os::unix::ffi::OsStrExt,
        ptr,
    };
    unsafe extern "C" {
        fn acl_get_file(path: *const libc::c_char, kind: libc::c_int) -> *mut c_void;
        fn acl_get_entry(
            acl: *mut c_void,
            index: libc::c_int,
            entry: *mut *mut c_void,
        ) -> libc::c_int;
        fn acl_free(acl: *mut c_void) -> libc::c_int;
    }
    let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| MailboxError::UnsafePath)?;
    // Darwin extended ACLs may grant access outside POSIX mode bits. Require
    // an absent/empty ACL on private spool objects (ACL_TYPE_EXTENDED = 0x100).
    // SAFETY: name is NUL-terminated; acl_get_file owns the returned allocation.
    let acl = unsafe { acl_get_file(name.as_ptr(), 0x100) };
    if acl.is_null() {
        return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
            Ok(())
        } else {
            Err(MailboxError::UnsafePath)
        };
    }
    let mut entry = ptr::null_mut();
    let status = unsafe { acl_get_entry(acl, 0, &mut entry) };
    let empty =
        status == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL);
    unsafe { acl_free(acl) };
    if empty {
        Ok(())
    } else {
        Err(MailboxError::UnsafePath)
    }
}
