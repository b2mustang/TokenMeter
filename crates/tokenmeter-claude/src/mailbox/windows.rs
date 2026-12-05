//! Pin directory handles against rename and create the leaf with an explicit
//! current-user-only inheritable ACL before SQLite creates any side files.
use super::MailboxError;
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, ErrorKind},
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{addr_of_mut, null_mut},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

type Result<T> = std::result::Result<T, MailboxError>;

struct LocalAllocation(*mut c_void);
impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: these Win32 security API results use the LocalFree allocator.
        unsafe {
            LocalFree(self.0);
        }
    }
}

struct UserToken(Vec<usize>);
impl UserToken {
    fn current() -> Result<Self> {
        let mut raw = null_mut();
        // SAFETY: successful OpenProcessToken returns an owned kernel handle.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
            return Err(MailboxError::UnsafePath);
        }
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut bytes = 0;
        unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut bytes);
        }
        if bytes < size_of::<TOKEN_USER>() as u32 {
            return Err(MailboxError::UnsafePath);
        }
        let mut info = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        // SAFETY: the buffer has TOKEN_USER alignment and the requested size.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                info.as_mut_ptr().cast(),
                bytes,
                &mut bytes,
            )
        } == 0
        {
            return Err(MailboxError::UnsafePath);
        }
        Ok(Self(info))
    }
    fn sid(&self) -> PSID {
        // SAFETY: the buffer returned by GetTokenInformation owns the SID.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
    fn create_directory(&self, path: &Path) -> Result<()> {
        let mut sid = null_mut();
        if unsafe { ConvertSidToStringSidW(self.sid(), &mut sid) } == 0 {
            return Err(MailboxError::UnsafePath);
        }
        let _text = LocalAllocation(sid.cast());
        // SAFETY: Windows returns a NUL-terminated UTF-16 SID string.
        let mut len = 0;
        while unsafe { *sid.add(len) } != 0 {
            len += 1;
        }
        let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(sid, len) })
            .map_err(|_| MailboxError::UnsafePath)?;
        let sddl: Vec<_> = format!("O:{sid}D:P(A;OICI;FA;;;{sid})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut desc = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut desc,
                null_mut(),
            )
        } == 0
        {
            return Err(MailboxError::UnsafePath);
        }
        let _desc = LocalAllocation(desc);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: desc,
            bInheritHandle: 0,
        };
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0
            && io::Error::last_os_error().kind() != ErrorKind::AlreadyExists
        {
            return Err(MailboxError::UnsafePath);
        }
        Ok(())
    }
    fn check_acl(&self, file: &File, directory: bool) -> Result<()> {
        let (mut owner, mut dacl, mut sd) = (null_mut(), null_mut(), null_mut());
        if unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut sd,
            )
        } != 0
        {
            return Err(MailboxError::UnsafePath);
        }
        let _sd = LocalAllocation(sd);
        if owner.is_null() || dacl.is_null() || unsafe { EqualSid(self.sid(), owner) } == 0 {
            return Err(MailboxError::UnsafePath);
        }
        // Accept only the single owner allow ACE used by this private directory
        // and its children. A NULL DACL would give everyone full access.
        let mut ace = null_mut();
        if unsafe { (*dacl).AceCount } != 1 || unsafe { GetAce(dacl, 0, &mut ace) } == 0 {
            return Err(MailboxError::UnsafePath);
        }
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err(MailboxError::UnsafePath);
        }
        let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
        let trustee = unsafe { addr_of_mut!((*allowed).SidStart).cast() };
        if unsafe { EqualSid(self.sid(), trustee) } == 0
            || u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0
            || (directory
                && (u32::from(header.AceFlags) & (CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE)
                    != CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE))
        {
            return Err(MailboxError::UnsafePath);
        }
        Ok(())
    }
}

fn open_node(path: &Path, directory: bool, check_acl: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | if check_acl { READ_CONTROL } else { 0 })
        .share_mode(
            FILE_SHARE_READ | FILE_SHARE_WRITE | if directory { 0 } else { FILE_SHARE_DELETE },
        )
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info = unsafe { zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(io::Error::from(ErrorKind::PermissionDenied));
    }
    Ok(file)
}

pub(super) struct Directory {
    path: PathBuf,
    user: UserToken,
    _handles: Vec<File>,
}
impl Directory {
    pub(super) fn open(path: &Path, create: bool) -> Result<Self> {
        let mut parts = path.components();
        let drive = match parts.next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(c) | Prefix::VerbatimDisk(c) => c,
                _ => return Err(MailboxError::UnsafePath),
            },
            _ => return Err(MailboxError::UnsafePath),
        };
        let root: Vec<_> = format!("{}:\\", char::from(drive))
            .encode_utf16()
            .chain([0])
            .collect();
        if !path.is_absolute()
            || unsafe { GetDriveTypeW(root.as_ptr()) } != 3
            || parts.any(|p| match p {
                Component::RootDir => false,
                Component::Normal(v) => v.encode_wide().any(|n| n == 0 || n == b':' as u16),
                _ => true,
            })
        {
            return Err(MailboxError::UnsafePath);
        }
        let parent = path.parent().ok_or(MailboxError::UnsafePath)?;
        let mut handles = Vec::new();
        for ancestor in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
            handles.push(open_node(ancestor, true, false)?);
        }
        let user = UserToken::current()?;
        if create {
            user.create_directory(path)?;
        }
        let leaf = open_node(path, true, true).map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                MailboxError::NotInitialized
            } else {
                MailboxError::UnsafePath
            }
        })?;
        user.check_acl(&leaf, true)?;
        handles.push(leaf);
        Ok(Self {
            path: path.to_owned(),
            user,
            _handles: handles,
        })
    }
    pub(super) fn database(&self, name: &str, create: bool) -> Result<PathBuf> {
        let path = self.path.join(name);
        if create {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => (),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.into()),
            }
        }
        for suffix in ["", "-journal", "-wal", "-shm"] {
            match open_node(&self.path.join(format!("{name}{suffix}")), false, true) {
                Ok(file) => self.user.check_acl(&file, false)?,
                Err(e) if e.kind() == ErrorKind::NotFound && !suffix.is_empty() => (),
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    return Err(MailboxError::NotInitialized);
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(path)
    }
}
