//! One local queue shared by the independent run ledgers. No process environment,
//! resolved connection, or bootstrap credential is part of a queued submission.
use super::*;
use crate::execution::platform::{FileAccess, private_file};
use rusqlite::{Connection, OptionalExtension, params};

const SCHEMA:&str = "
CREATE TABLE IF NOT EXISTS preparations (
    parent TEXT NOT NULL, execution BLOB NOT NULL, child TEXT UNIQUE NOT NULL,
    visit BLOB NOT NULL, PRIMARY KEY(parent, execution)
);
CREATE TABLE IF NOT EXISTS launches (
    child TEXT PRIMARY KEY, parent TEXT NOT NULL, execution BLOB NOT NULL,
    attached INTEGER NOT NULL, intent BLOB NOT NULL, result BLOB, cancelled INTEGER NOT NULL DEFAULT 0,
    done INTEGER NOT NULL DEFAULT 0, UNIQUE(parent, execution)
);
CREATE INDEX IF NOT EXISTS launches_parent ON launches(parent,attached,done);
CREATE TABLE IF NOT EXISTS paused (child TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS holds (target TEXT NOT NULL, origin TEXT NOT NULL, PRIMARY KEY(target,origin));
";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Intent {
    pub visit: LaunchVisit,
    pub submission: RunSubmission,
    pub workspace: PathBuf,
    pub original_input: Option<serde_json::Value>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Outcome {
    pub reply: LaunchReply,
    pub receipt: Option<serde_json::Value>,
}

pub(super) struct Entry {
    pub child: RunId,
    pub intent: Intent,
    pub result: Option<Outcome>,
    pub cancelled: bool,
    pub done: bool,
}

pub(super) struct Journal(Connection);

fn decode<T: serde::de::DeserializeOwned>(bytes: Vec<u8>) -> Result<T, NativeV2CliError> {
    openengine_cluster_protocol::bounded_json_from_slice(&bytes).map_err(local_error)
}

impl Journal {
    pub fn open(root: &Path) -> Result<Self, NativeV2CliError> {
        prepare_private_directory(&root.join("launches"))?;
        let path = root.join("launches/queue.sqlite3");
        let _guard = private_file(&path, FileAccess::ReadWrite).map_err(local_io)?;
        let db = Connection::open(&path).map_err(local_error)?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(local_error)?;
        db.execute_batch(SCHEMA).map_err(local_error)?;
        Ok(Self(db))
    }

    pub fn read(root: &Path) -> Result<Option<Self>, NativeV2CliError> {
        let path = root.join("launches/queue.sqlite3");
        if !require_existing_ledger(&path).map_err(local_io)? {
            return Ok(None);
        }
        let _guard = private_file(&path, FileAccess::Read).map_err(local_io)?;
        let db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(local_error)?;
        Ok(Some(Self(db)))
    }

    /// Allocate before pinning source or publishing a visit ref. A lost ack at
    /// any later boundary must reopen this exact checkout, including its Git nonce.
    pub fn reserve(&self, visit: &LaunchVisit) -> Result<RunId, LaunchError> {
        let parent = visit.parent_run_id.as_str();
        let execution = serde_json::to_vec(&visit.execution).map_err(|_| LaunchError::Obsolete)?;
        let bytes = serde_json::to_vec(visit).map_err(|_| LaunchError::Obsolete)?;
        self.0.execute("INSERT INTO preparations(parent,execution,child,visit) VALUES(?,?,?,?) ON CONFLICT(parent,execution) DO NOTHING",params![parent,&execution,uuid::Uuid::now_v7().to_string(),&bytes]).map_err(|_|LaunchError::Unavailable)?;
        let (id, original) = self
            .0
            .query_row(
                "SELECT child,visit FROM preparations WHERE parent=? AND execution=?",
                params![parent, &execution],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .map_err(|_| LaunchError::Unavailable)?;
        if bytes != original {
            return Err(LaunchError::Obsolete);
        }
        let id = RunId::new(id);
        validate_local_run_id(&id).map_err(|_| LaunchError::Obsolete)?;
        Ok(id)
    }

    pub fn accept(&mut self, child: &RunId, intent: &Intent) -> Result<(), NativeV2CliError> {
        let visit = &intent.visit;
        let parent = visit.parent_run_id.as_str();
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(local_error)?;
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM launches WHERE child=? AND cancelled=1)",
                [parent],
                |row| row.get::<_, bool>(0),
            )
            .map_err(local_error)?
        {
            return Err(local_message("parent run cancelled"));
        }
        tx.execute(
            "INSERT INTO launches (child,parent,execution,attached,intent) VALUES(?,?,?,?,?)",
            params![
                child.as_str(),
                parent,
                serde_json::to_vec(&visit.execution).map_err(local_error)?,
                visit.kind == RunRelationship::Handoff,
                serde_json::to_vec(intent).map_err(local_error)?
            ],
        )
        .map_err(local_error)?;
        if tx
            .execute(
                "DELETE FROM preparations WHERE child=? AND visit=?",
                params![
                    child.as_str(),
                    serde_json::to_vec(visit).map_err(local_error)?
                ],
            )
            .map_err(local_error)?
            != 1
        {
            return Err(local_message(
                "launch preparation no longer belongs to this visit",
            ));
        }
        if visit.kind == RunRelationship::Handoff {
            tx.execute(
                "INSERT INTO holds SELECT ?,origin FROM holds WHERE target=?",
                [child.as_str(), parent],
            )
            .map_err(local_error)?;
        }
        tx.commit().map_err(local_error)
    }

    pub fn entry(&self, child: &RunId) -> Result<Option<Entry>, NativeV2CliError> {
        let Some((intent, result, cancelled, done)) = self
            .0
            .query_row(
                "SELECT intent,result,cancelled,done FROM launches WHERE child=?",
                [child.as_str()],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, Option<Vec<u8>>>(1)?,
                        r.get(2)?,
                        r.get(3)?,
                    ))
                },
            )
            .optional()
            .map_err(local_error)?
        else {
            return Ok(None);
        };
        Ok(Some(Entry {
            child: child.clone(),
            intent: decode(intent)?,
            result: result.map(decode).transpose()?,
            cancelled,
            done,
        }))
    }

    pub fn lookup(&self, visit: &LaunchVisit) -> Result<Option<Entry>, NativeV2CliError> {
        let child = self
            .0
            .query_row(
                "SELECT child FROM launches WHERE parent=? AND execution=?",
                params![
                    visit.parent_run_id.as_str(),
                    serde_json::to_vec(&visit.execution).map_err(local_error)?
                ],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(local_error)?;
        match child {
            Some(id) => self.entry(&RunId::new(id)),
            None => Ok(None),
        }
    }

    pub fn visible(&self) -> ResultOf<Vec<RunId>> {
        self.children(
            "SELECT child FROM launches WHERE done=0 OR cancelled=1 OR result IS NOT NULL",
        )
    }

    pub fn paused(&self, child: &RunId) -> ResultOf<bool> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM paused WHERE child=?)",
                [child.as_str()],
                |row| row.get(0),
            )
            .map_err(local_error)
    }

    pub fn pause_child(&self, child: &RunId, pause: bool) -> ResultOf<()> {
        let sql = if pause {
            "INSERT OR IGNORE INTO paused VALUES (?)"
        } else {
            "DELETE FROM paused WHERE child=?"
        };
        self.0.execute(sql, [child.as_str()]).map_err(local_error)?;
        Ok(())
    }

    pub fn pending(&self) -> Result<Vec<RunId>, NativeV2CliError> {
        self.children("SELECT child FROM launches WHERE done=0")
    }

    fn children(&self, query: &str) -> ResultOf<Vec<RunId>> {
        let mut statement = self.0.prepare(query).map_err(local_error)?;
        statement
            .query_map([], |r| r.get::<_, String>(0).map(RunId::new))
            .map_err(local_error)?
            .collect::<Result<_, _>>()
            .map_err(local_error)
    }

    pub fn settle(&self, id: &RunId, outcome: &Outcome) -> Result<(), NativeV2CliError> {
        self.0
            .execute(
                "UPDATE launches SET result=? WHERE child=? AND cancelled=0 AND result IS NULL",
                params![
                    serde_json::to_vec(outcome).map_err(local_error)?,
                    id.as_str()
                ],
            )
            .map_err(local_error)?;
        Ok(())
    }

    pub fn done(&self, id: &RunId) -> Result<(), NativeV2CliError> {
        self.0
            .execute("UPDATE launches SET done=1 WHERE child=?", [id.as_str()])
            .map_err(local_error)?;
        Ok(())
    }

    pub fn cancel(&self, id: &RunId) -> Result<(), NativeV2CliError> {
        self.0.execute("WITH RECURSIVE owned(id) AS (SELECT ? UNION SELECT child FROM launches JOIN owned ON parent=owned.id WHERE attached=1 AND done=0)
            UPDATE launches SET cancelled=1 WHERE child IN owned AND done=0",[id.as_str()]).map_err(local_error)?;
        Ok(())
    }

    pub fn held(&self, id: &RunId) -> Result<bool, NativeV2CliError> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM holds WHERE target=?)",
                [id.as_str()],
                |r| r.get(0),
            )
            .map_err(local_error)
    }

    pub fn hold(&self, id: &RunId) -> Result<(), NativeV2CliError> {
        self.0.execute("WITH RECURSIVE owned(id) AS (SELECT ?1 UNION SELECT child FROM launches JOIN owned ON parent=owned.id WHERE attached=1 AND done=0)
            INSERT OR IGNORE INTO holds SELECT id,?1 FROM owned",[id.as_str()]).map_err(local_error)?;
        Ok(())
    }

    pub fn release(&self, id: &RunId) -> Result<bool, NativeV2CliError> {
        self.0
            .execute("DELETE FROM holds WHERE origin=?", [id.as_str()])
            .map(|n| n > 0)
            .map_err(local_error)
    }
}
