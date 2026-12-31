use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, Error, Result};

pub(crate) fn open_durable(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path)?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.busy_timeout(Duration::from_secs(5))?;
    let journal: String =
        connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if journal != "wal" {
        return Err(Error::InvalidQuery);
    }
    connection.pragma_update(None, "synchronous", "FULL")?;
    Ok(connection)
}

/// 只读连接：与写连接共享 WAL 快照，但 `query_only` 阻止任何写入或 DDL。
pub(crate) fn open_reader(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.pragma_update(None, "query_only", "ON")?;
    Ok(connection)
}
