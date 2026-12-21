//! Shared run workspace and session-private homes for provider processes.

use std::fs;
use std::io;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::Mutex;

use crate::execution::driver::DriverCancellation;
use crate::execution::process::{HostedProcessIdentity, LocalProcessRunner, ProcessRunnerError};
use crate::native_v2_runner::{DriverControl, DriverInvocation};

use super::{ProviderProcessRunners, ProviderSessionCore, home_scope, process_scope};

#[derive(Clone, Copy)]
pub(crate) struct ProviderFilesystemConfig<'a> {
    pub(crate) runners: ProviderProcessRunners,
    pub(crate) root: &'a Path,
    pub(crate) workspace: &'a Path,
}

pub(crate) struct ProviderExecution<'a> {
    config: ProviderFilesystemConfig<'a>,
    invocation: &'a DriverInvocation,
    session: &'a ProviderSessionCore,
    files: Mutex<Option<Arc<ProviderExecutionFiles>>>,
}

impl<'a> ProviderExecution<'a> {
    pub(crate) fn workspace(&self) -> &Path {
        self.config.workspace
    }

    pub(crate) fn new(
        config: ProviderFilesystemConfig<'a>,
        invocation: &'a DriverInvocation,
        session: &'a ProviderSessionCore,
    ) -> Self {
        Self {
            config,
            invocation,
            session,
            files: Mutex::new(None),
        }
    }

    pub(crate) async fn prepare(
        &self,
        control: &DriverControl,
    ) -> Result<Arc<ProviderExecutionFiles>, ProcessRunnerError> {
        let mut files = self.files.lock().await;
        if let Some(files) = files.as_ref() {
            files.ensure_idle()?;
            return Ok(files.clone());
        }
        let specification = self.specification(control).await?;
        let prepared =
            tokio::task::spawn_blocking(move || ProviderExecutionFiles::prepare(specification))
                .await
                .map_err(|_| {
                    ProcessRunnerError::Launch(
                        "provider filesystem preparation task failed".to_owned(),
                    )
                })??;
        let prepared = Arc::new(prepared);
        *files = Some(prepared.clone());
        Ok(prepared)
    }

    async fn specification(
        &self,
        control: &DriverControl,
    ) -> Result<ExecutionFilesystemSpec, ProcessRunnerError> {
        let scope = process_scope(self.invocation).map_err(|_| {
            ProcessRunnerError::InvalidCommand("provider filesystem scope is invalid".to_owned())
        })?;
        let home_scope = home_scope(self.invocation).map_err(|_| {
            ProcessRunnerError::InvalidCommand("provider home scope is invalid".to_owned())
        })?;
        let (runner, home) = self
            .config
            .runners
            .turn_process(self.config.root, (scope, home_scope))?;
        let home = self.session.retain_home(home).await?;
        let identity = match self.config.runners {
            ProviderProcessRunners::Hosted(pool) => Some(pool.identity(scope)?),
            ProviderProcessRunners::Local => None,
        };
        self.session
            .conversation_owner(identity.map(|identity| {
                crate::native_v2_runner::conversations::ConversationOwner {
                    home: home.path().to_owned(),
                    uid: identity.uid(),
                    gid: identity.gid(),
                }
            }))
            .await;
        Ok(ExecutionFilesystemSpec {
            runner,
            home,
            root: self.config.root.join(format!(
                "execution-{}",
                self.invocation.provider_home_slot.get()
            )),
            candidate: self.config.workspace.to_owned(),
            identity,
            cancellation: control.cancellation(),
        })
    }
}

pub(super) struct PrivateDirectory {
    path: PathBuf,
    processes: AtomicUsize,
}

impl PrivateDirectory {
    pub(super) fn retained(path: PathBuf) -> Self {
        Self {
            path,
            processes: AtomicUsize::new(0),
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn create(path: PathBuf) -> io::Result<Self> {
        create_private_directory(&path)?;
        Ok(Self::retained(path))
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        // An unproven process exit must leave files intact for whole-run cleanup.
        if self.processes.load(Ordering::Acquire) != 0 {
            return;
        }
        if fs::symlink_metadata(&self.path).is_ok_and(|metadata| metadata.is_dir()) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

struct ExecutionFilesystemSpec {
    runner: LocalProcessRunner,
    home: Arc<PrivateDirectory>,
    root: PathBuf,
    candidate: PathBuf,
    identity: Option<HostedProcessIdentity>,
    cancellation: DriverCancellation,
}

pub(crate) struct ProviderExecutionFiles {
    pub(crate) runner: LocalProcessRunner,
    pub(crate) workspace: PathBuf,
    scratch: PathBuf,
    // The provider-visible `TMPDIR` for `scratch`, when a short link could be trusted.
    scratch_link: Option<PathBuf>,
    home: Arc<PrivateDirectory>,
    root: PrivateDirectory,
}

impl ProviderExecutionFiles {
    fn prepare(specification: ExecutionFilesystemSpec) -> Result<Self, ProcessRunnerError> {
        Self::prepare_io(specification).map_err(|error| {
            ProcessRunnerError::Launch(format!("provider filesystem preparation failed: {error}"))
        })
    }

    fn prepare_io(specification: ExecutionFilesystemSpec) -> io::Result<Self> {
        check_cancelled(&specification.cancellation)?;
        let root = PrivateDirectory::create(specification.root.clone())?;
        let scratch = root.path.join("tmp");
        create_private_directory(&scratch)?;
        set_owner(&scratch, specification.identity)?;
        let workspace = specification.candidate;
        set_owner(&root.path, specification.identity)?;
        Ok(Self {
            runner: specification.runner,
            workspace,
            scratch_link: link_scratch(&scratch, specification.identity.is_some()),
            scratch,
            home: specification.home,
            root,
        })
    }

    pub(crate) fn home(&self) -> &Path {
        self.home.path()
    }

    /// Private local files for adapter command and process lifecycle tests.
    #[cfg(test)]
    pub(crate) fn for_test(
        root: &Path,
        scope: crate::execution::process::HostedProcessScope,
    ) -> Result<Self, ProcessRunnerError> {
        let (runner, home) = ProviderProcessRunners::Local.turn_process(root, (scope, scope))?;
        // The scratch and execution directories live beside the session home, which turn_process
        // already created, so a test never has to invent a second naming scheme.
        let scratch = home.join("scratch");
        let execution = home.join("execution");
        create_private_directory(&scratch)
            .map_err(|error| ProcessRunnerError::Launch(error.to_string()))?;
        create_private_directory(&execution)
            .map_err(|error| ProcessRunnerError::Launch(error.to_string()))?;
        Ok(Self {
            runner,
            workspace: root.to_path_buf(),
            scratch_link: None,
            scratch,
            home: Arc::new(PrivateDirectory::retained(home)),
            root: PrivateDirectory::retained(execution),
        })
    }

    pub(crate) fn scratch_text(&self) -> Result<String, ProcessRunnerError> {
        let scratch = self.scratch_link.as_deref().unwrap_or(&self.scratch);
        scratch.to_str().map(str::to_owned).ok_or_else(|| {
            ProcessRunnerError::InvalidCommand(
                "provider scratch path is not valid UTF-8".to_owned(),
            )
        })
    }

    pub(crate) fn begin_process(&self) {
        self.root.processes.fetch_add(1, Ordering::AcqRel);
        self.home.processes.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn process_reaped(&self) {
        self.root.processes.fetch_sub(1, Ordering::AcqRel);
        self.home.processes.fetch_sub(1, Ordering::AcqRel);
    }

    fn ensure_idle(&self) -> Result<(), ProcessRunnerError> {
        if self.root.processes.load(Ordering::Acquire) != 0 {
            return Err(ProcessRunnerError::Launch(
                "previous provider process cleanup was not confirmed".to_owned(),
            ));
        }
        Ok(())
    }
}

impl Drop for ProviderExecutionFiles {
    fn drop(&mut self) {
        // Like the execution root, the link remains while an unproven process may still use it.
        if self.root.processes.load(Ordering::Acquire) == 0
            && let Some(link) = &self.scratch_link
            && fs::read_link(link).is_ok_and(|target| target == self.scratch)
        {
            let _ = fs::remove_file(link);
        }
    }
}

#[cfg(target_os = "linux")]
const SCRATCH_LINK_DIRECTORY: &str = "/tmp";

/// Linux limits Unix socket paths to 107 bytes, and scratch below a state or storage directory can
/// use most of them, so providers get a short `/tmp/zs-<random>` link to it as `TMPDIR`. Scratch
/// files stay in the execution root under whole-run cleanup; only the link is outside it. The
/// supervisor keeps owning the link, so a hosted provider can neither remove nor redirect it. An
/// untrusted directory or any link failure keeps the full scratch path.
#[cfg(target_os = "linux")]
fn link_scratch(scratch: &Path, hosted: bool) -> Option<PathBuf> {
    let mut random = [0_u8; 8];
    if !scratch.is_absolute()
        || !trusted_link_directory(hosted)
        || getrandom::fill(&mut random).is_err()
    {
        return None;
    }
    // An unpredictable name cannot be claimed in advance, and symlink(2) never replaces an entry.
    let link =
        Path::new(SCRATCH_LINK_DIRECTORY).join(format!("zs-{:016x}", u64::from_ne_bytes(random)));
    std::os::unix::fs::symlink(scratch, &link)
        .ok()
        .map(|()| link)
}

#[cfg(not(target_os = "linux"))]
fn link_scratch(_scratch: &Path, _hosted: bool) -> Option<PathBuf> {
    None
}

// No other user may replace the link: the directory is owned by root or this user and is sticky
// or not group/other-writable. Hosted identities also need search access, and
// `fs.protected_symlinks` lets them follow the link in a sticky world-writable directory only when
// the directory and the link have the same owner.
#[cfg(target_os = "linux")]
fn trusted_link_directory(hosted: bool) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(metadata) = fs::symlink_metadata(SCRATCH_LINK_DIRECTORY) else {
        return false;
    };
    // SAFETY: geteuid only observes process identity.
    let user = unsafe { libc::geteuid() };
    let (owner, mode) = (metadata.uid(), metadata.mode());
    metadata.is_dir()
        && (owner == 0 || owner == user)
        && (mode & libc::S_ISVTX != 0 || mode & 0o022 == 0)
        && (!hosted || (owner == user && mode & 0o001 != 0))
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    crate::execution::platform::create_private_directory(path)
}

fn check_cancelled(cancellation: &DriverCancellation) -> io::Result<()> {
    if cancellation.is_cancelled() {
        return Err(io::Error::other(
            "provider filesystem preparation cancelled",
        ));
    }
    Ok(())
}

fn set_owner(path: &Path, identity: Option<HostedProcessIdentity>) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(identity) = identity {
        std::os::unix::fs::lchown(path, Some(identity.uid()), Some(identity.gid()))?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (path, identity);
    Ok(())
}

// Hosted filesystem preparation canonicalizes paths before writers start. Pin every component
// without resolving fresh symlinks: O_NOFOLLOW on an absolute open protects only its leaf.
#[cfg(target_os = "linux")]
fn open_copy_root(path: &Path) -> io::Result<fs::File> {
    use std::os::fd::AsRawFd;
    use std::path::Component;

    let path = std::path::absolute(path)?;
    let mut source = open_copy_directory(libc::AT_FDCWD, Path::new("/"))?;
    let mut parents = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                if let Some(parent) = parents.pop() {
                    source = parent;
                }
            }
            Component::Normal(name) => {
                let child = open_copy_directory(source.as_raw_fd(), Path::new(name))?;
                parents.push(source);
                source = child;
            }
            Component::Prefix(_) => return Err(io::Error::other("invalid candidate path")),
        }
    }
    Ok(source)
}

#[cfg(target_os = "linux")]
fn open_copy_directory(parent: std::os::fd::RawFd, name: &Path) -> io::Result<fs::File> {
    let source = open_copy_source(parent, name)?;
    if !source.metadata()?.is_dir() {
        return Err(io::Error::other("candidate path is not a directory"));
    }
    Ok(source)
}

// O_PATH pins an entry without following symlinks or opening FIFOs/devices for I/O.
#[cfg(target_os = "linux")]
fn open_copy_source(parent: std::os::fd::RawFd, name: &Path) -> io::Result<fs::File> {
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;

    let name = std::ffi::CString::new(name.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("invalid candidate path"))?;
    // SAFETY: name is NUL-terminated and parent is a live directory descriptor or AT_FDCWD.
    let descriptor = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor whose ownership is transferred to File exactly once.
    Ok(unsafe { fs::File::from_raw_fd(descriptor) })
}

#[cfg(target_os = "linux")]
fn copy_source_path(source: &fs::File) -> PathBuf {
    use std::os::fd::AsRawFd;

    PathBuf::from(format!("/proc/self/fd/{}", source.as_raw_fd()))
}

#[cfg(target_os = "linux")]
fn read_copy_symlink(source: &fs::File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStringExt;

    let mut buffer = [0_u8; libc::PATH_MAX as usize];
    // SAFETY: source pins a symlink, the empty name selects that inode, and buffer is writable.
    let length = unsafe {
        libc::readlinkat(
            source.as_raw_fd(),
            c"".as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    let length = usize::try_from(length).map_err(|_| io::Error::last_os_error())?;
    if length == buffer.len() {
        return Err(io::Error::other(
            "candidate symlink target exceeds its bound",
        ));
    }
    Ok(std::ffi::OsString::from_vec(buffer[..length].to_vec()).into())
}

#[derive(Clone, Copy, Default)]
pub(crate) struct WorkspaceCopyOptions<'a> {
    pub(crate) skip_socket: Option<&'a dyn Fn(&Path)>,
    pub(crate) skip_cache_directories: bool,
}

struct CopySpecification<'a> {
    #[cfg(target_os = "linux")]
    identity: Option<HostedProcessIdentity>,
    cancellation: &'a DriverCancellation,
    options: WorkspaceCopyOptions<'a>,
    root: &'a Path,
}

impl CopySpecification<'_> {
    fn cache_tag_applies(&self, destination: &Path) -> bool {
        self.options.skip_cache_directories
            && destination.strip_prefix(self.root).is_ok_and(|relative| {
                !relative.as_os_str().is_empty()
                    && !relative.components().any(|part| {
                        let name = part.as_os_str();
                        name == ".git"
                            || (cfg!(any(target_os = "macos", windows))
                                && name.eq_ignore_ascii_case(".git"))
                    })
            })
    }
}

const CACHE_TAG_SIGNATURE: &[u8; 43] = b"Signature: 8a477f597d28d172789f06886806bc55";

fn valid_cache_tag(mut file: fs::File) -> io::Result<bool> {
    let mut signature = [0; 43];
    match file.read_exact(&mut signature) {
        Ok(()) => Ok(&signature == CACHE_TAG_SIGNATURE),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn tagged_cache_directory(source: &fs::File) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    let marker = match open_copy_source(source.as_raw_fd(), Path::new("CACHEDIR.TAG")) {
        Ok(marker) => marker,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // O_PATH pins the marker without following symlinks or opening special files for I/O.
    if !marker.metadata()?.is_file() {
        return Ok(false);
    }
    valid_cache_tag(fs::File::open(copy_source_path(&marker))?)
}

#[cfg(not(target_os = "linux"))]
fn tagged_cache_directory(source: &Path) -> io::Result<bool> {
    let marker = source.join("CACHEDIR.TAG");
    let metadata = match fs::symlink_metadata(&marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Ok(false);
    }
    valid_cache_tag(open_workspace_file(&marker)?)
}

fn skip_socket(
    metadata: &fs::Metadata,
    destination: &Path,
    notice: Option<&dyn Fn(&Path)>,
) -> bool {
    #[cfg(unix)]
    let is_socket = {
        use std::os::unix::fs::FileTypeExt;
        metadata.file_type().is_socket()
    };
    #[cfg(not(unix))]
    let is_socket = {
        let _ = metadata;
        false
    };
    if is_socket && let Some(notice) = notice {
        notice(destination);
        return true;
    }
    false
}

#[cfg(target_os = "linux")]
fn copy_owned_entry(
    source: fs::File,
    destination: &Path,
    specification: &CopySpecification<'_>,
) -> io::Result<()> {
    check_cancelled(specification.cancellation)?;
    let metadata = source.metadata()?;
    if skip_socket(&metadata, destination, specification.options.skip_socket) {
        return Ok(());
    }
    if metadata.is_dir()
        && specification.cache_tag_applies(destination)
        && tagged_cache_directory(&source)?
    {
        return Ok(());
    }
    copy_contents(&source, destination, &metadata, specification)?;
    set_owner(destination, specification.identity)?;
    preserve_times(destination, &metadata)
}

#[cfg(target_os = "linux")]
fn copy_contents(
    source: &fs::File,
    destination: &Path,
    metadata: &fs::Metadata,
    specification: &CopySpecification<'_>,
) -> io::Result<()> {
    if metadata.file_type().is_symlink() {
        return std::os::unix::fs::symlink(read_copy_symlink(source)?, destination);
    }
    if metadata.is_dir() {
        return copy_directory(source, destination, metadata, specification);
    }
    if !metadata.is_file() {
        return Err(io::Error::other(format!(
            "candidate contains an unsupported filesystem entry {:?}",
            destination.file_name().unwrap_or_default()
        )));
    }
    copy_file(source, destination, specification.cancellation)?;
    fs::set_permissions(destination, metadata.permissions())
}

#[cfg(target_os = "linux")]
fn copy_directory(
    source: &fs::File,
    destination: &Path,
    metadata: &fs::Metadata,
    specification: &CopySpecification<'_>,
) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    create_private_directory(destination)?;
    for entry in fs::read_dir(copy_source_path(source))? {
        check_cancelled(specification.cancellation)?;
        let name = entry?.file_name();
        // Resolve only this child against the pinned parent; a renamed ancestor is never followed.
        let child = open_copy_source(source.as_raw_fd(), Path::new(&name))?;
        copy_owned_entry(child, &destination.join(name), specification)?;
    }
    fs::set_permissions(destination, metadata.permissions())
}

#[cfg(target_os = "linux")]
fn copy_file(
    source: &fs::File,
    destination: &Path,
    cancellation: &DriverCancellation,
) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    // The O_PATH handle pins this regular inode even if writers rename or replace its entry.
    let source = fs::File::open(copy_source_path(source))?;
    let mut destination = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)?;
    // SAFETY: both descriptors refer to live, independently opened regular files.
    let cloned =
        unsafe { libc::ioctl(destination.as_raw_fd(), libc::FICLONE, source.as_raw_fd()) } == 0;
    if !cloned {
        io::copy(
            &mut CancellableReader {
                source,
                cancellation,
            },
            &mut destination,
        )?;
    }
    check_cancelled(cancellation)
}

struct CancellableReader<'a> {
    source: fs::File,
    cancellation: &'a DriverCancellation,
}

impl Read for CancellableReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        check_cancelled(self.cancellation)?;
        self.source.read(buffer)
    }
}

#[cfg(target_os = "linux")]
fn preserve_times(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("invalid copied path"))?;
    let times = [
        libc::timespec {
            tv_sec: metadata.atime(),
            tv_nsec: metadata.atime_nsec(),
        },
        libc::timespec {
            tv_sec: metadata.mtime(),
            tv_nsec: metadata.mtime_nsec(),
        },
    ];
    // SAFETY: the path and both timestamps remain live; symlink targets are never followed.
    if unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            path.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Copies one entry into a new, caller-owned private destination without sharing mutable inodes.
/// The caller owns source quiescence and ensures the destination lies outside the source tree.
pub(crate) fn copy_workspace_entry(source: &Path, destination: &Path) -> io::Result<()> {
    let (_signal, receiver) = tokio::sync::watch::channel(false);
    copy_workspace_entry_until_stopped(source, destination, &DriverCancellation::new(receiver))
}

pub(crate) fn copy_workspace_entry_until_stopped(
    source: &Path,
    destination: &Path,
    cancellation: &DriverCancellation,
) -> io::Result<()> {
    copy_workspace_entry_with_options(
        source,
        destination,
        cancellation,
        WorkspaceCopyOptions::default(),
    )
}

/// Only workspace checkpoint capture opts into socket and cache omission. Notices name destinations;
/// the caller strips its private staging root before publishing workspace-relative paths.
#[cfg(target_os = "linux")]
pub(crate) fn copy_workspace_entry_with_options(
    source: &Path,
    destination: &Path,
    cancellation: &DriverCancellation,
    options: WorkspaceCopyOptions<'_>,
) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let source = std::path::absolute(source)?;
    let parent = open_copy_root(
        source
            .parent()
            .ok_or_else(|| io::Error::other("workspace entry has no parent"))?,
    )?;
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::other("workspace entry has no name"))?;
    let pinned = open_copy_source(parent.as_raw_fd(), Path::new(name))?;
    copy_owned_entry(
        pinned,
        destination,
        &CopySpecification {
            identity: None,
            cancellation,
            options,
            root: destination,
        },
    )
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn copy_workspace_entry_with_options(
    source: &Path,
    destination: &Path,
    cancellation: &DriverCancellation,
    options: WorkspaceCopyOptions<'_>,
) -> io::Result<()> {
    copy_workspace_entry_with_specification(
        source,
        destination,
        &CopySpecification {
            cancellation,
            options,
            root: destination,
        },
    )
}

#[cfg(not(target_os = "linux"))]
fn copy_workspace_entry_with_specification(
    source: &Path,
    destination: &Path,
    specification: &CopySpecification<'_>,
) -> io::Result<()> {
    check_cancelled(specification.cancellation)?;
    let metadata = fs::symlink_metadata(source)?;
    if skip_socket(&metadata, destination, specification.options.skip_socket) {
        return Ok(());
    }
    if metadata.file_type().is_symlink() {
        return copy_workspace_symlink(source, destination, &metadata);
    }
    if metadata.is_dir() {
        if specification.cache_tag_applies(destination) && tagged_cache_directory(source)? {
            return Ok(());
        }
        return copy_workspace_directory(source, destination, &metadata, specification);
    }
    if !metadata.is_file() {
        return Err(io::Error::other(format!(
            "workspace contains an unsupported filesystem entry {:?}",
            source.file_name().unwrap_or_default()
        )));
    }
    copy_workspace_file(source, destination, &metadata, specification.cancellation)
}

#[cfg(not(target_os = "linux"))]
fn copy_workspace_directory(
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
    specification: &CopySpecification<'_>,
) -> io::Result<()> {
    create_private_directory(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        copy_workspace_entry_with_specification(
            &entry.path(),
            &destination.join(entry.file_name()),
            specification,
        )?;
    }
    fs::set_permissions(destination, metadata.permissions())
}

#[cfg(not(target_os = "linux"))]
fn copy_workspace_file(
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
    cancellation: &DriverCancellation,
) -> io::Result<()> {
    let input = open_workspace_file(source)?;
    #[cfg(target_os = "macos")]
    if let Some(output) = clone_workspace_file(&input, destination, metadata) {
        output.set_permissions(metadata.permissions())?;
        return preserve_workspace_file_times(&output, metadata);
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    io::copy(
        &mut CancellableReader {
            source: input,
            cancellation,
        },
        &mut output,
    )?;
    check_cancelled(cancellation)?;
    output.set_permissions(metadata.permissions())?;
    preserve_workspace_file_times(&output, metadata)
}

// APFS clones share data blocks until either side is written, so staging costs no data copy.
// Clones carry BSD file flags such as `uchg`, which would block the mode update and removal of the
// staged tree, so flagged sources take the portable copy. Any clone failure (other volume types,
// another volume, a missing symbol) also falls back, and the copy reports real failures.
#[cfg(target_os = "macos")]
fn clone_workspace_file(
    input: &fs::File,
    destination: &Path,
    metadata: &fs::Metadata,
) -> Option<fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::macos::fs::MetadataExt;
    use std::os::unix::ffi::OsStrExt;

    // libc does not export these clonefile(2) flags.
    const CLONE_NOFOLLOW: u32 = 0x0001;
    const CLONE_NOOWNERCOPY: u32 = 0x0002;

    if metadata.st_flags() != 0 {
        return None;
    }
    let fclonefileat = fclonefileat()?;
    let name = std::ffi::CString::new(destination.as_os_str().as_bytes()).ok()?;
    // SAFETY: input is a live descriptor and name is NUL-terminated; ACLs are not copied.
    let cloned = unsafe {
        fclonefileat(
            input.as_raw_fd(),
            libc::AT_FDCWD,
            name.as_ptr(),
            CLONE_NOFOLLOW | CLONE_NOOWNERCOPY,
        )
    } == 0;
    if !cloned {
        return None;
    }
    // The clone keeps the source mode, which may deny writing; metadata updates need no write access.
    match open_workspace_file(destination) {
        Ok(output) => Some(output),
        Err(_) => {
            let _ = fs::remove_file(destination);
            None
        }
    }
}

#[cfg(target_os = "macos")]
type CloneFileAt =
    unsafe extern "C" fn(libc::c_int, libc::c_int, *const libc::c_char, u32) -> libc::c_int;

// Resolved at runtime, as std::fs::copy does, so the binary still loads where it is missing.
#[cfg(target_os = "macos")]
fn fclonefileat() -> Option<CloneFileAt> {
    static SYMBOL: std::sync::OnceLock<Option<CloneFileAt>> = std::sync::OnceLock::new();
    *SYMBOL.get_or_init(|| {
        // SAFETY: the name is NUL-terminated and RTLD_DEFAULT searches the loaded images.
        let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"fclonefileat".as_ptr()) };
        // SAFETY: a non-null fclonefileat symbol has the clonefile(2) signature declared above.
        (!symbol.is_null())
            .then(|| unsafe { std::mem::transmute::<*mut libc::c_void, CloneFileAt>(symbol) })
    })
}

#[cfg(not(target_os = "linux"))]
fn open_workspace_file(source: &Path) -> io::Result<fs::File> {
    crate::execution::platform::open_readonly_file(source)
}

#[cfg(not(target_os = "linux"))]
fn preserve_workspace_file_times(output: &fs::File, metadata: &fs::Metadata) -> io::Result<()> {
    let mut times = fs::FileTimes::new();
    if let Ok(modified) = metadata.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = metadata.accessed() {
        times = times.set_accessed(accessed);
    }
    output.set_times(times)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn copy_workspace_symlink(
    source: &Path,
    destination: &Path,
    _metadata: &fs::Metadata,
) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(source)?, destination)
}

#[cfg(windows)]
fn copy_workspace_symlink(
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;

    let target = fs::read_link(source)?;
    if metadata.file_attributes() & 0x10 != 0 {
        std::os::windows::fs::symlink_dir(target, destination)
    } else {
        std::os::windows::fs::symlink_file(target, destination)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
