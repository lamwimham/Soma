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
