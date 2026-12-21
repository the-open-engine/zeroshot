//! Read provider-owned stores without launching a process or changing their databases.
use crate::agents::harnesses::Descriptor;
use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

fn connection(path: &Path) -> Option<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.busy_timeout(Duration::from_millis(100)).ok()?;
    Some(conn)
}

type Stamp = (Option<SystemTime>, u64);
type Titles = Arc<HashMap<String, String>>;
type Version = (Stamp, Stamp, u32);
static TITLES: LazyLock<Mutex<HashMap<PathBuf, (Version, Titles)>>> = LazyLock::new(Mutex::default);

/// SQLite's file change counter, which every committed write outside WAL mode advances even when
/// the file keeps its size and the clock has not ticked.
fn change_counter(db: &Path) -> u32 {
    let mut header = [0u8; 28];
    std::fs::File::open(db)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut header))
        .map_or(0, |()| {
            u32::from_be_bytes([header[24], header[25], header[26], header[27]])
        })
}

fn stamp(path: &Path) -> Stamp {
    path.metadata()
        .map_or((None, 0), |m| (m.modified().ok(), m.len()))
}

/// Generated conversation titles by session id, from the descriptor's `transcript.titles` store.
/// Read again only when the database or its write-ahead log changes, so status requests reuse the
/// last read.
pub(in crate::agents) fn conversation_titles(home: &Path, d: &Descriptor) -> Titles {
    if d.transcript.titles.is_empty() {
        return Titles::default();
    }
    let path = d.transcript.resolve(home, &d.transcript.titles);
    let db = path.as_path();
    if !db.is_file() {
        return Titles::default();
    }
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    let stamps = (stamp(db), stamp(Path::new(&wal)), change_counter(db));
    let cached = TITLES.lock().get(db).cloned();
    if let Some((seen, titles)) = &cached
        && *seen == stamps
    {
        return Arc::clone(titles);
    }
    let read = || -> Option<HashMap<String, String>> {
        let conn = connection(db)?;
        let mut query = conn
            .prepare("SELECT conversation_id, title FROM conversation_summaries WHERE title != ''")
            .ok()?;
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                ))
            })
            .ok()?;
        Some(
            rows.filter_map(Result::ok)
                .filter_map(|(id, title)| {
                    let (id, title) = (id?, title?.trim().to_owned());
                    (!id.is_empty() && !title.is_empty()).then_some((id, title))
                })
                .collect(),
        )
    };
    // A locked or half-written store keeps the titles read last time.
    let Some(titles) = read() else {
        return cached.map(|(_, titles)| titles).unwrap_or_default();
    };
    let titles = Arc::new(titles);
    let mut cache = TITLES.lock();
    if cache.len() >= 16 {
        cache.clear();
    }
    cache.insert(db.to_owned(), (stamps, Arc::clone(&titles)));
    titles
}
