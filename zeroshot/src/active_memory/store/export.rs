//! Independent inventory reader: never initializes, migrates or repairs the store.
use openengine_cluster_protocol::{
    MemoryExportLesson, MemoryExportRequest, MemoryExportResponse, MemoryExportScope,
};
use super::*;

/// Read all selected active lessons in one WAL-aware transaction. An absent database is empty.
/// No controller, source checkout or run history is needed. Errors contain no record bodies.
pub fn export_memory(
    path: &Path,
    request: &MemoryExportRequest,
) -> Result<MemoryExportResponse, ActiveMemoryError> {
    request
        .validate()
        .map_err(|error| ActiveMemoryError::Invalid(error.into()))?;
    let Some(mut connection) = open_readonly(path)? else {
        return Ok(MemoryExportResponse::default());
    };
    let transaction = connection.transaction()?;
    let version: u32 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !matches!(version, 1 | DATABASE_SCHEMA_VERSION) {
        return Err(ActiveMemoryError::Invalid(
            "unsupported database schema".into(),
        ));
    }
    let result = read_snapshot(&transaction, request, version)?;
    transaction.commit()?;
    check_readonly_sidecars(path)?;
    Ok(result)
}

fn read_snapshot(
    connection: &Connection,
    request: &MemoryExportRequest,
    version: u32,
) -> Result<MemoryExportResponse, ActiveMemoryError> {
    validate_schema(connection, version)?;
    check_capacity(connection)?;
    let repository = resolve_repository(connection, request)?;
    let mut result = MemoryExportResponse::default();
    let timestamps = if version == 1 {
        "NULL,NULL,revision"
    } else {
        "created_at,updated_at,timestamp_revision"
    };
    let mut statement = connection.prepare(&format!(
        "SELECT id,revision,kind,repository,graph_hash,node_id,body,{timestamps},deleted FROM active_memory_records
         ORDER BY id COLLATE BINARY"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let Some(projected) = project_lesson(row, request, &repository)? else {
            continue;
        };
        if (request.repository.is_none() || repository.is_some())
            && repository
                .as_ref()
                .is_none_or(|id| projected.repository_id.as_ref() == Some(id))
            && request.matches(&projected)
        {
            result.lessons.push(projected);
        }
    }
    result
        .validate(request)
        .map_err(|error| ActiveMemoryError::Invalid(error.into()))?;
    Ok(result)
}

fn project_lesson(
    row: &rusqlite::Row<'_>,
    request: &MemoryExportRequest,
    repository: &Option<String>,
) -> Result<Option<MemoryExportLesson>, ActiveMemoryError> {
    let id: String = row.get(0)?;
    let revision: u64 = row.get(1)?;
    let kind: String = row.get(2)?;
    let repo: Option<String> = row.get(3)?;
    let hash: Option<String> = row.get(4)?;
    let node: Option<String> = row.get(5)?;
    let body: Option<String> = row.get(6)?;
    let timestamp_revision: u64 = row.get(9)?;
    let deleted: u32 = row.get(10)?;
    if !matches!(deleted, 0 | 1)
        || (deleted == 1) != body.is_none()
        || timestamp_revision != revision
        || !matches!(kind.as_str(), "repository" | "graph")
    {
        return Err(ActiveMemoryError::Invalid(
            "invalid stored lesson columns".into(),
        ));
    }
    let lesson = body.as_deref().map(decode_lesson).transpose()?;
    if let Some(lesson) = &lesson {
        let columns = scope_columns(&lesson.scope);
        if lesson.id != id
            || lesson.revision != revision
            || columns
                != (
                    kind.as_str(),
                    repo.as_deref(),
                    hash.as_deref(),
                    node.as_deref(),
                )
        {
            return Err(ActiveMemoryError::Invalid(
                "stored lesson columns disagree with body".into(),
            ));
        }
    }
    let projected = MemoryExportLesson {
        id,
        revision,
        scope: if kind == "repository" {
            MemoryExportScope::Repository
        } else {
            MemoryExportScope::Graph
        },
        repository: request
            .repository
            .as_ref()
            .filter(|_| repository.is_some() && &repo == repository)
            .cloned(),
        repository_id: repo,
        graph_hash: hash,
        node_id: node,
        title: lesson
            .as_ref()
            .map_or_else(|| "retired".into(), |lesson| lesson.title.clone()),
        recommendation: lesson
            .as_ref()
            .map_or_else(|| "retired".into(), |lesson| lesson.recommendation.clone()),
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    };
    // Validate retained rows before omitting tombstones from the export.
    projected
        .validate()
        .map_err(|error| ActiveMemoryError::Invalid(error.into()))?;
    Ok((deleted == 0).then_some(projected))
}

fn validate_schema(connection: &Connection, version: u32) -> Result<(), ActiveMemoryError> {
    let generation: u64 = connection.query_row(
        "SELECT generation FROM active_memory_meta WHERE singleton=1",
        [],
        |row| row.get(0),
    )?;
    let _ = generation;
    let mut statement = connection.prepare("PRAGMA table_info(active_memory_records)")?;
    let columns: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut expected = vec![
        ("id", "TEXT"),
        ("revision", "INTEGER"),
        ("deleted", "INTEGER"),
        ("kind", "TEXT"),
        ("repository", "TEXT"),
        ("graph_hash", "TEXT"),
        ("node_id", "TEXT"),
        ("body", "TEXT"),
    ];
    if version == DATABASE_SCHEMA_VERSION {
        expected.extend([
            ("created_at", "INTEGER"),
            ("updated_at", "INTEGER"),
            ("timestamp_revision", "INTEGER"),
        ]);
    }
    if columns
        .iter()
        .map(|(name, ty)| (name.as_str(), ty.as_str()))
        .collect::<Vec<_>>()
        != expected
    {
        return Err(ActiveMemoryError::Invalid(
            "unsupported database schema".into(),
        ));
    }
    Ok(())
}

fn resolve_repository(
    connection: &Connection,
    request: &MemoryExportRequest,
) -> Result<Option<String>, ActiveMemoryError> {
    let Some(name) = &request.repository else {
        return Ok(request.repository_id.clone());
    };
    let keys = super::super::runtime::github_repository_keys(name)?;
    let mut found = Vec::new();
    for key in keys {
        // Tombstones retain the namespace even when all its live lessons were deleted.
        if connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM active_memory_records WHERE repository=?1)",
            [&key],
            |row| row.get::<_, bool>(0),
        )? {
            found.push(key);
        }
    }
    if found.len() > 1 {
        return Err(ActiveMemoryError::AmbiguousRepository(found.join(", ")));
    }
    Ok(found.pop())
}

fn open_readonly(path: &Path) -> Result<Option<Connection>, ActiveMemoryError> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(ActiveMemoryError::UnsafeStorage);
    }
    reject_symlink_ancestors(path)?;
    let parent = path.parent().ok_or(ActiveMemoryError::UnsafeStorage)?;
    if let Some(metadata) = optional_metadata(parent)? {
        check_private(&metadata, true)?;
        let directory = crate::execution::platform::open_directory(parent)?;
        crate::execution::platform::validate_private_file(&directory)
            .map_err(|_| ActiveMemoryError::UnsafeStorage)?;
    }
    let Some(metadata) = optional_metadata(path)? else {
        return Ok(None);
    };
    check_private(&metadata, false)?;
    let file = crate::execution::platform::open_readonly_file(path)?;
    crate::execution::platform::validate_private_file(&file)
        .map_err(|_| ActiveMemoryError::UnsafeStorage)?;
    check_readonly_sidecars(path)?;
    // Do not use immutable=1: it silently ignores committed, uncheckpointed WAL content.
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    Ok(Some(connection))
}

fn check_readonly_sidecars(path: &Path) -> Result<(), ActiveMemoryError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        let sidecar = PathBuf::from(sidecar);
        check_readonly_sidecar(&sidecar, crate::execution::platform::open_readonly_file)?;
    }
    Ok(())
}

fn check_readonly_sidecar(
    path: &Path,
    mut open: impl FnMut(&Path) -> std::io::Result<fs::File>,
) -> Result<(), ActiveMemoryError> {
    // SQLite can unlink sidecars as its last writer closes. Recheck metadata on
    // retry so a recreated file still undergoes the ownership and link checks.
    for _ in 0..3 {
        let Some(metadata) = optional_metadata(path)? else {
            return Ok(());
        };
        check_private(&metadata, false)?;
        match open(path) {
            Ok(file) => {
                // SQLite may recreate this child with the token's default owner on Windows.
                // The parent is already verified private; validate without normalizing its ACL.
                return crate::execution::platform::validate_private_inherited_file(&file)
                    .map_err(|_| ActiveMemoryError::UnsafeStorage);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::WouldBlock,
        "active memory sidecar changed repeatedly during export",
    )
    .into())
}

#[cfg(test)]
#[path = "export/tests.rs"]
mod tests;
