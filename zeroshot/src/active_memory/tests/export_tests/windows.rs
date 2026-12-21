use super::*;

fn sddl(path: &Path) -> Vec<u8> {
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$ErrorActionPreference='Stop'; (Get-Acl -LiteralPath $env:ZS_MEMORY_ACL_PATH).Sddl",
        ])
        // Windows PowerShell cannot load modules from a parent's PowerShell 7 module path.
        .env_remove("PSModulePath")
        .env("ZS_MEMORY_ACL_PATH", path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn grant_everyone_read(path: &Path) {
    let output = std::process::Command::new("icacls.exe")
        .arg(path)
        .args(["/grant", "*S-1-1-0:(R)"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn export_validates_windows_acls_without_repairing_them() {
    let root = private_root();
    let path = root.path().join("lessons.sqlite3");
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    store.apply_batch(&[create(draft("a"))]).unwrap();
    let before = sddl(&path);
    let parent_before = sddl(root.path());
    assert_eq!(export(&path).lessons.len(), 1);
    assert_eq!(sddl(&path), before);
    assert_eq!(sddl(root.path()), parent_before);
    // An extra Everyone read grant makes the file unsafe, though still readable by this user.
    grant_everyone_read(&path);
    let unsafe_acl = sddl(&path);
    assert_ne!(unsafe_acl, before);
    assert!(matches!(
        export_memory(&path, &Default::default()),
        Err(ActiveMemoryError::UnsafeStorage)
    ));
    assert_eq!(sddl(&path), unsafe_acl);
    assert_eq!(sddl(root.path()), parent_before);
}

#[test]
fn export_reads_recreated_sqlite_sidecars_without_changing_their_owner_or_acl() {
    let root = private_root();
    let path = root.path().join("lessons.sqlite3");
    {
        let mut store = ActiveMemoryStore::open(&path).unwrap();
        store.apply_batch(&[create(draft("a"))]).unwrap();
    }
    let wal = path.with_file_name("lessons.sqlite3-wal");
    let shm = path.with_file_name("lessons.sqlite3-shm");
    assert!(!wal.exists() && !shm.exists());
    // An independent SQLite writer recreates children with the token's default owner,
    // which differs from the explicit current-user owner on elevated Windows hosts.
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer
        .execute_batch("UPDATE active_memory_meta SET generation=generation+1;")
        .unwrap();
    let inspected = [root.path(), &path, &wal, &shm];
    let before = inspected.map(sddl);
    let database = std::fs::read(&path).unwrap();
    assert_eq!(export(&path).lessons[0].id, "a");
    assert_eq!(inspected.map(sddl), before);
    assert_eq!(std::fs::read(&path).unwrap(), database);
    grant_everyone_read(&wal);
    let unsafe_acl = sddl(&wal);
    assert_ne!(unsafe_acl, before[2]);
    assert!(matches!(
        export_memory(&path, &Default::default()),
        Err(ActiveMemoryError::UnsafeStorage)
    ));
    assert_eq!(sddl(&wal), unsafe_acl);
    assert_eq!(sddl(root.path()), before[0]);
    assert_eq!(std::fs::read(&path).unwrap(), database);
}
