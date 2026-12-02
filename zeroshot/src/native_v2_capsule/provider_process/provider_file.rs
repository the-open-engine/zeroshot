//! Replace provider configuration without following worker-created links.
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

/// Files are fully written and assigned to the private home's owner before atomic publication.
/// Linux pins that directory so a concurrent worker cannot redirect the privileged operation.
pub(crate) fn write_provider_file(home: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut staged = ProviderFile::new(home, name)?;
    staged.temporary.write_all(bytes)?;
    staged.publish()
}

/// Writes `name` in `directories` below the home, created as needed and given the home's owner.
/// Linux opens each one relative to the one before and never through a link, so a worker that
/// replaces one meanwhile cannot redirect the privileged write.
pub(crate) fn write_provider_file_below(
    home: &Path,
    directories: &[&str],
    name: &str,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    one_component(name)?;
    #[cfg(target_os = "linux")]
    let mut staged = {
        let visible = directories
            .iter()
            .fold(home.to_path_buf(), |path, directory| path.join(directory));
        fs::create_dir_all(home)?;
        let home = open_directory(home)?;
        let mut directory = home.try_clone()?;
        for child in directories {
            directory = owned_child(&directory, child, &home)?;
        }
        ProviderFile::pinned(directory, &visible, name)?
    };
    #[cfg(not(target_os = "linux"))]
    let mut staged = {
        fs::create_dir_all(home)?;
        let mut directory = home.to_path_buf();
        for child in directories {
            one_component(child)?;
            directory.push(child);
            match crate::execution::platform::create_private_directory(&directory) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                _ => {}
            }
            // A link is no directory here.
            if !fs::symlink_metadata(&directory)?.is_dir() {
                return Err(io::Error::other("provider directory is not a directory"));
            }
        }
        ProviderFile::new(&directory, name)?
    };
    staged.temporary.write_all(bytes)?;
    staged.publish()
}

fn one_component(name: &str) -> io::Result<()> {
    if matches!(
        Path::new(name).components().collect::<Vec<_>>().as_slice(),
        [Component::Normal(_)]
    ) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "provider filename must be one normal component",
    ))
}

#[cfg(target_os = "linux")]
fn open_directory(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

/// Creates or opens `name` in the open `parent`, refuses a link, and gives it the home's owner.
#[cfg(target_os = "linux")]
fn owned_child(parent: &fs::File, name: &str, home: &fs::File) -> io::Result<fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    one_component(name)?;
    let name = std::ffi::CString::new(name).map_err(io::Error::other)?;
    // SAFETY: mkdirat is confined to the open parent and one checked component.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    // SAFETY: the open parent and the terminated name stay live; O_NOFOLLOW refuses a link.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor transferred to File exactly once.
    let child = unsafe { fs::File::from_raw_fd(descriptor) };
    assign_owner(&child, home)?;
    Ok(child)
}

/// The temporary stays private to its creator until the complete file is published.
pub(crate) struct ProviderFile {
    temporary: tempfile::NamedTempFile,
    #[cfg(target_os = "linux")]
    directory: fs::File,
    destination: PathBuf,
    visible_path: PathBuf,
}

impl ProviderFile {
    pub(crate) fn new(home: &Path, name: &str) -> io::Result<Self> {
        one_component(name)?;
        fs::create_dir_all(home)?;
        #[cfg(target_os = "linux")]
        return Self::pinned(open_directory(home)?, home, name);
        #[cfg(not(target_os = "linux"))]
        return Ok(Self {
            temporary: tempfile::NamedTempFile::new_in(home)?,
            destination: home.join(name),
            visible_path: home.join(name),
        });
    }

    /// Stages `name` in the open `directory`, which `visible` names.
    #[cfg(target_os = "linux")]
    fn pinned(directory: fs::File, visible: &Path, name: &str) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        let pinned = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
        Ok(Self {
            temporary: tempfile::NamedTempFile::new_in(&pinned)?,
            directory,
            destination: pinned.join(name),
            visible_path: visible.join(name),
        })
    }

    #[cfg(feature = "contributed-harnesses")]
    pub(crate) fn writer(&self) -> io::Result<fs::File> {
        self.temporary.as_file().try_clone()
    }

    pub(crate) fn publish(self) -> io::Result<PathBuf> {
        #[cfg(target_os = "linux")]
        assign_owner(self.temporary.as_file(), &self.directory)?;
        self.temporary
            .persist(&self.destination)
            .map_err(|failure| failure.error)?;
        Ok(self.visible_path)
    }
}

#[cfg(target_os = "linux")]
fn assign_owner(file: &fs::File, directory: &fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    let owner = directory.metadata()?;
    let current = file.metadata()?;
    if current.uid() == owner.uid() && current.gid() == owner.gid() {
        return Ok(());
    }
    // SAFETY: the live descriptor refers to our exclusively created file; no worker path is followed.
    if unsafe { libc::fchown(file.as_raw_fd(), owner.uid(), owner.gid()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
