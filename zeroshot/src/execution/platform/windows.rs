use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;

use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetFileInformationByHandle, OPEN_ALWAYS, OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};

use super::FileAccess;
mod controller;
mod rename;
pub(crate) use rename::rename_in_parent;
pub(crate) mod security;
pub(crate) use controller::{
    ControllerChild, controller_termination, guard_controller_console, spawn_controller,
    stop_controller,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub(crate) struct FileIdentity {
    volume: u32,
    index: u64,
}

pub(crate) fn process_exists(pid: u32) -> io::Result<bool> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    if pid == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid process ID",
        ));
    }
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(false)
        } else {
            Err(error)
        };
    }
    let wait = unsafe { WaitForSingleObject(handle, 0) };
    let result = match wait {
        WAIT_OBJECT_0 => Ok(false),
        WAIT_TIMEOUT => Ok(true),
        _ => Err(io::Error::last_os_error()),
    };
    unsafe {
        CloseHandle(handle);
    }
    result
}

pub(crate) fn file_identity(file: &File) -> io::Result<FileIdentity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    check(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) })?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("reparse points are not permitted"));
    }
    Ok(FileIdentity {
        volume: info.dwVolumeSerialNumber,
        index: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    })
}

pub(crate) fn open_identity(path: &Path) -> io::Result<File> {
    open(
        path,
        FILE_READ_ATTRIBUTES | READ_CONTROL,
        OPEN_EXISTING,
        None,
    )
}

pub(crate) fn open_readonly_file(path: &Path) -> io::Result<File> {
    let file = open(path, GENERIC_READ, OPEN_EXISTING, None)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("path is not a regular file"));
    }
    Ok(file)
}

pub(crate) fn private_directory(path: &Path) -> io::Result<()> {
    create_directory(path)?;
    let file = open(
        path,
        FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC,
        OPEN_EXISTING,
        None,
    )?;
    if !file.metadata()?.is_dir() {
        return Err(io::Error::other("private path is not a directory"));
    }
    security::protect(file.as_raw_handle())
}

pub(crate) fn private_file(path: &Path, access: FileAccess) -> io::Result<File> {
    let descriptor = security::PrivateSecurity::new()?;
    let (rights, disposition) = file_access(access);
    let file = open(path, rights, disposition, Some(&descriptor))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("private path is not a file"));
    }
    if access.repairs_security() {
        security::protect(file.as_raw_handle())?;
    }
    validate_private_file(&file)?;
    Ok(file)
}

/// Normalize an inherited child only after its parent has been verified private.
pub(crate) fn private_inherited_file(path: &Path) -> io::Result<()> {
    let file = open(
        path,
        FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC | WRITE_OWNER,
        OPEN_EXISTING,
        None,
    )?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("private child is not a regular file"));
    }
    security::protect_inherited(file.as_raw_handle())
}

pub(crate) fn validate_private_file(file: &File) -> io::Result<()> {
    security::validate(file.as_raw_handle())
}

/// Validate an inherited child of an already verified private directory without repair.
pub(crate) fn validate_private_inherited_file(file: &File) -> io::Result<()> {
    security::validate_inherited(file.as_raw_handle())
}

fn open(
    path: &Path,
    rights: u32,
    disposition: u32,
    security: Option<&security::PrivateSecurity>,
) -> io::Result<File> {
    let attributes = security.map(security::PrivateSecurity::attributes);
    let handle = unsafe {
        CreateFileW(
            wide(path)?.as_ptr(),
            rights,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            attributes
                .as_ref()
                .map_or(std::ptr::null(), std::ptr::from_ref),
            disposition,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_handle(handle) };
    file_identity(&file)?;
    Ok(file)
}

pub(crate) fn commit_file(temporary: &Path, destination: &Path, parent: &Path) -> io::Result<()> {
    if temporary.parent() != Some(parent) || destination.parent() != Some(parent) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "state commit requires one directory",
        ));
    }
    let name = destination.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "missing destination file name")
    })?;
    rename_in_parent(temporary, name, true)
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
    if value.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains NUL",
        ));
    }
    value.push(0);
    Ok(value)
}

pub(super) fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn create_directory(path: &Path) -> io::Result<()> {
    if !path.exists() {
        if let Some(parent) = path.parent().filter(|parent| !parent.exists()) {
            private_directory(parent)?;
        }
        if let Err(error) = create_private_directory(path) {
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
    }
    Ok(())
}

fn file_access(access: FileAccess) -> (u32, u32) {
    match access {
        FileAccess::Read => (GENERIC_READ, OPEN_EXISTING),
        FileAccess::ReadWrite => (GENERIC_READ | GENERIC_WRITE | WRITE_DAC, OPEN_ALWAYS),
        FileAccess::CreateNew => (GENERIC_READ | GENERIC_WRITE | WRITE_DAC, CREATE_NEW),
    }
}

/// Creates exactly one new private directory, preserving collision detection.
pub(crate) fn create_private_directory(path: &Path) -> io::Result<()> {
    let descriptor = security::PrivateSecurity::new()?;
    let attributes = descriptor.attributes();
    check(unsafe { CreateDirectoryW(wide(path)?.as_ptr(), &attributes) })
}

pub(crate) fn open_directory(path: &Path) -> io::Result<File> {
    let file = open_identity(path)?;
    if !file.metadata()?.is_dir() {
        return Err(io::Error::other("path is not a directory"));
    }
    Ok(file)
}
