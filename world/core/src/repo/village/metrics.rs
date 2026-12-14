//! One bounded-memory pipe handles both a 50k-blob tree and large binaries.
use crate::{host, repo::loc};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, Read},
    path::Path,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Measured {
    pub metric: i64,
    pub loc: i64,
}

fn classify_measurement(prefix: &[u8], lines: u64, size: u64) -> Option<Measured> {
    let binary = prefix.contains(&0);
    if !binary && loc::generated_header(prefix) {
        return None;
    }
    let opaque = binary || (size >= 2048 && size > 250 * lines);
    let metric = if opaque { size.div_ceil(40) } else { lines };
    let loc = if opaque { 0 } else { lines.min(100_000) as i64 };
    Some(Measured {
        metric: metric.clamp(1, 100_000) as i64,
        loc,
    })
}

fn measure(mut reader: impl Read, size: u64) -> Option<Option<Measured>> {
    let mut chunk = [0u8; 32768];
    let mut prefix = Vec::new();
    let mut lines = 0u64;
    let mut total = 0u64;
    let mut tail = None;
    loop {
        let n = reader.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        let part = &chunk[..n];
        prefix.extend_from_slice(&part[..n.min(4096 - prefix.len())]);
        lines += part.iter().filter(|&&b| b == b'\n').count() as u64;
        total += n as u64;
        tail = part.last().copied();
    }
    if total != size {
        return None;
    }
    lines += u64::from(tail.is_some_and(|b| b != b'\n'));
    Some(classify_measurement(&prefix, lines, size))
}

pub(super) fn file_measured(path: &Path) -> Option<Option<Measured>> {
    let f = std::fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    measure(f, size)
}

#[cfg(test)]
pub(super) fn file(path: &Path) -> Option<Option<i64>> {
    Some(file_measured(path)?.map(|m| m.metric))
}

fn blob_size(line: &str, expected: &str) -> Option<u64> {
    let mut fields = line.split_whitespace();
    if fields.next() != Some(expected) || fields.next() != Some("blob") {
        return None;
    }
    fields.next()?.parse().ok()
}

/// Measures every blob, reading through git only the ones no earlier replay has
/// seen. A whole-history replay of a large repository streams over a gigabyte,
/// so after the first one a new HEAD costs only its new blobs.
pub(super) fn blobs(root: &str, ids: BTreeSet<&str>) -> Option<BTreeMap<String, Measured>> {
    let mut sizes = BTreeMap::new();
    let mut unknown = Vec::new();
    store::recall(&ids, &mut sizes, &mut unknown);
    if unknown.is_empty() {
        return Some(sizes);
    }
    let mut input = Vec::new();
    for id in &unknown {
        input.extend_from_slice(id.as_bytes());
        input.push(b'\n');
    }
    let command = host::run_strings(&["git", "-C", root, "cat-file", "--batch"]);
    let fresh = host::read_pipeline(&command, &input, Duration::from_secs(180), |mut reader| {
        let mut fresh = Vec::with_capacity(unknown.len());
        let mut line = String::new();
        for expected in &unknown {
            line.clear();
            reader.read_line(&mut line).ok()?;
            let size = blob_size(&line, expected)?;
            fresh.push((*expected, measure((&mut reader).take(size), size)?));
            let mut separator = [0];
            reader.read_exact(&mut separator).ok()?;
            if separator[0] != b'\n' {
                return None;
            }
        }
        Some(fresh)
    })?;
    store::remember(&fresh);
    for (id, measured) in fresh {
        if let Some(m) = measured {
            sizes.insert(id.to_owned(), m);
        }
    }
    Some(sizes)
}

/// Blob measurements depend only on content, so an object id settles one for
/// good. The table is shared by every repository and survives restarts.
mod store {
    use super::Measured;
    use parking_lot::Mutex;
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::path::PathBuf;
    use std::sync::LazyLock;

    /// Bump when `classify_measurement` changes, so stale measurements are dropped.
    const VERSION: u32 = 1;
    const MAGIC: &[u8; 4] = b"ZWVB";
    const RECORD: usize = 40;
    /// SHA-1 ids are zero-padded; SHA-256 ids fill the key.
    type Key = [u8; 32];
    /// Metric and LOC; a metric of -1 records a generated file, which has no parcel.
    type Value = (i32, i32);

    #[derive(Default)]
    struct Table {
        loaded: bool,
        known: HashMap<Key, Value>,
    }
    static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(Mutex::default);

    fn key(oid: &str) -> Option<Key> {
        if oid.len() != 40 && oid.len() != 64 {
            return None;
        }
        let mut out = [0; 32];
        for (i, pair) in oid.as_bytes().chunks(2).enumerate() {
            let hex = std::str::from_utf8(pair).ok()?;
            out[i] = u8::from_str_radix(hex, 16).ok()?;
        }
        Some(out)
    }

    fn pack(m: Option<Measured>) -> Value {
        m.map_or((-1, 0), |m| (m.metric as i32, m.loc as i32))
    }

    fn unpack((metric, loc): Value) -> Option<Measured> {
        (metric >= 0).then_some(Measured {
            metric: i64::from(metric),
            loc: i64::from(loc),
        })
    }

    fn path() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        Some(
            crate::host::home_dir()
                .join(".cache/zeroshot-world")
                .join(format!("village-blobs-v{VERSION}.bin")),
        )
    }

    fn read(into: &mut HashMap<Key, Value>) {
        let Some(bytes) = path().and_then(|p| std::fs::read(p).ok()) else {
            return;
        };
        if bytes.get(..4) != Some(MAGIC) || bytes.get(4..8) != Some(&VERSION.to_le_bytes()) {
            return;
        }
        for record in bytes[8..].chunks_exact(RECORD) {
            let (k, v) = record.split_at(32);
            let int = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap_or_default());
            into.entry(k.try_into().unwrap_or_default())
                .or_insert((int(&v[..4]), int(&v[4..])));
        }
    }

    /// Other World processes share the file: merge theirs, then replace it
    /// atomically, so a race can only drop entries, never corrupt them.
    fn write(table: &mut Table) {
        let Some(path) = path() else { return };
        read(&mut table.known);
        let mut bytes = Vec::with_capacity(8 + table.known.len() * RECORD);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        for (k, (metric, loc)) in &table.known {
            bytes.extend_from_slice(k);
            bytes.extend_from_slice(&metric.to_le_bytes());
            bytes.extend_from_slice(&loc.to_le_bytes());
        }
        let Some(dir) = path.parent() else { return };
        let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
        if std::fs::create_dir_all(dir).is_ok() && std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub(super) fn recall<'a>(
        ids: &BTreeSet<&'a str>,
        sizes: &mut BTreeMap<String, Measured>,
        unknown: &mut Vec<&'a str>,
    ) {
        let mut table = TABLE.lock();
        if !table.loaded {
            table.loaded = true;
            read(&mut table.known);
        }
        for &id in ids {
            match key(id).and_then(|k| table.known.get(&k)) {
                Some(&value) => {
                    if let Some(m) = unpack(value) {
                        sizes.insert(id.to_owned(), m);
                    }
                }
                None => unknown.push(id),
            }
        }
    }

    pub(super) fn remember(fresh: &[(&str, Option<Measured>)]) {
        let mut table = TABLE.lock();
        let mut added = false;
        for (id, measured) in fresh {
            if let Some(k) = key(id) {
                added |= table.known.insert(k, pack(*measured)).is_none();
            }
        }
        if added {
            write(&mut table);
        }
    }
}
