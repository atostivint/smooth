//! The sessions of OpenCode, from the database it keeps on this computer. Nothing is written there.
use crate::sqlite::Db;
use smooth_core::agents::Row;
use std::ffi::CStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The folder OpenCode keeps its database in, when there is one.
pub fn root() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = env("OPENCODE_DATA_DIR").or_else(|| env("XDG_DATA_HOME").map(|p| p.join("opencode"))).or_else(|| env("USERPROFILE").map(|p| p.join(r".local\share\opencode")))?;
    dir.join("opencode.db").is_file().then_some(dir)
}
fn database(root: &Path) -> PathBuf {
    root.join("opencode.db")
}

/// Changes whenever something was written, and costs next to nothing to ask for. `None` when OpenCode
/// has not been used on this computer.
pub fn stamp(root: &Path) -> Option<(u64, SystemTime)> {
    let db = database(root);
    // OpenCode writes to the second file while it runs; the time in the folder lags behind.
    let m = File::open(db.with_extension("db-wal")).or_else(|_| File::open(&db)).ok()?.metadata().ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Only sessions touched in the last days that are not archived. The status is OpenCode's own:
/// a session is at work while `time_busy` is newer than `time_idle`, or while it holds an execution
/// claim (`time_suspended`) or a waiting doorbell. Otherwise `idle_outcome` says how it ended.
/// A question tool still running is a question the user has not answered yet.
const SESSIONS: &CStr = c"
SELECT s.id, COALESCE(s.title, ''), COALESCE(s.directory, ''), COALESCE(s.parent_id, ''),
  COALESCE(CAST(s.time_busy AS TEXT), ''),
  CASE
    WHEN (s.time_busy IS NOT NULL AND s.time_busy > COALESCE(s.time_idle, -1)) OR s.time_suspended IS NOT NULL THEN 'running'
    WHEN s.idle_outcome = 'succeeded' THEN 'completed'
    WHEN s.idle_outcome = 'failed' THEN 'failed'
    ELSE ''
  END,
  CASE WHEN s.doorbell = 1 THEN 1 ELSE 0 END,
  CASE WHEN (s.time_busy IS NOT NULL AND s.time_busy > COALESCE(s.time_idle, -1)) AND EXISTS (
    SELECT 1 FROM session_part p
    WHERE p.session_id = s.id AND p.type = 'tool'
      AND json_extract(p.data, '$.name') = 'question'
      AND json_extract(p.data, '$.state.status') = 'running'
  ) THEN 'user_input' ELSE '' END
FROM session_v2 s
WHERE s.time_updated > (CAST(strftime('%s', 'now') AS INTEGER) * 1000 - ?1 * 86400000)
  AND s.time_archived IS NULL
ORDER BY s.time_updated DESC
LIMIT 300";

/// The folder a session works in, as its name: `C:/Users/elekt/Projets/smooth` is `smooth`.
fn folder(dir: &str) -> String {
    let trimmed = dir.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    if name.is_empty() {
        dir.to_string()
    } else {
        name.to_string()
    }
}

/// `None` when there is no such database, or one of a version this does not understand.
pub fn read(root: &Path) -> Option<Vec<Row>> {
    let rows = Db::open(&database(root))?.rows(SESSIONS, 2)?;
    let row = |v: Vec<String>| {
        let [id, title, directory, parent, run, status, queued, request] = <[String; 8]>::try_from(v).ok()?;
        let title = if title.trim().is_empty() { "OpenCode".into() } else { title };
        Some(Row { id, title, project: folder(&directory), parent, run, status, queued: queued == "1", request, background: String::new() })
    };
    rows.into_iter().map(row).collect()
}

/// The address that opens a session in OpenCode Desktop. Its own deep-link rules: an id that starts
/// with `ses`, letters, digits and a few signs only, and no path that climbs anywhere.
pub fn link(session: &str) -> Option<String> {
    let tail = session.strip_prefix("ses")?;
    let ok = !tail.is_empty() && session.len() <= 256 && !session.contains("..") && session.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    ok.then(|| format!("opencode://session/{session}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_only_real_session_ids() {
        assert_eq!(link("ses_d52f7423bffdLMItRGcxUnqGkh").as_deref(), Some("opencode://session/ses_d52f7423bffdLMItRGcxUnqGkh"));
        for bad in ["", "ses", "msg_1", "ses_a/b", "ses_..", "ses_a b", "ses_a\nb", &format!("ses_{}", "a".repeat(300))] {
            assert_eq!(link(bad), None, "{bad}");
        }
    }
    #[test]
    fn a_folder_is_its_name() {
        assert_eq!((folder("C:/Users/elekt/Projets/smooth/"), folder("C:\\Users\\elekt"), folder("C:/")), ("smooth".into(), "elekt".into(), "C:".into()));
    }
}
