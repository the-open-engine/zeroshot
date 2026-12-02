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
        if !matches!(
            Path::new(name).components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "provider filename must be one normal component",
            ));
        }
        fs::create_dir_all(home)?;
        #[cfg(target_os = "linux")]
        let directory = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(home)?
        };
        #[cfg(target_os = "linux")]
        let pinned = {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
        };
        #[cfg(not(target_os = "linux"))]
        let pinned = home.to_path_buf();
        let temporary = tempfile::NamedTempFile::new_in(&pinned)?;
        Ok(Self {
            temporary,
            #[cfg(target_os = "linux")]
            directory,
            destination: pinned.join(name),
            visible_path: home.join(name),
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

/// Creates one directory below a worker-owned home, refuses links, and gives it the home's owner.
pub(crate) fn owned_directory(path: &Path, home: &Path) -> io::Result<()> {
    match crate::execution::platform::create_private_directory(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(io::Error::other("provider directory is not a directory"));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = fs::metadata(home)?;
        if metadata.uid() != owner.uid() || metadata.gid() != owner.gid() {
            std::os::unix::fs::lchown(path, Some(owner.uid()), Some(owner.gid()))?;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = home;
    Ok(())
}
