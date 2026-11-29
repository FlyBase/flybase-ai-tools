//! Open a standalone release index without creating SQLite sidecars.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
    time::Duration,
};
use url::Url;

pub(super) fn open(configured_path: &Path) -> Result<Connection> {
    let uri = immutable_uri(configured_path)?;
    let db = Connection::open_with_flags(
        uri.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .with_context(|| format!("open SQLite release index {}", configured_path.display()))?;
    db.busy_timeout(Duration::ZERO)?;
    Ok(db)
}

pub(super) fn immutable_uri(configured_path: &Path) -> Result<Url> {
    let path = configured_path
        .canonicalize()
        .with_context(|| format!("locate SQLite release index {}", configured_path.display()))?;
    require_no_sidecars(configured_path)?;
    if path != configured_path {
        require_no_sidecars(&path)?;
    }
    let mut header = [0; 20];
    File::open(&path)?.read_exact(&mut header)?;
    // Bytes 18 and 19 record the write/read format. A WAL-mode index can
    // depend on unmounted data even when there are no visible sidecars.
    ensure!(
        &header[..16] == b"SQLite format 3\0" && header[18..20] == [1, 1],
        "{} must be a sealed rollback-mode SQLite file",
        path.display()
    );
    let mut uri = Url::from_file_path(&path)
        .map_err(|_| anyhow::anyhow!("invalid SQLite release index path"))?;
    uri.set_query(Some("mode=ro&immutable=1"));
    Ok(uri)
}

fn require_no_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        match fs::symlink_metadata(&sidecar) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("inspect SQLite sidecar"),
            Ok(_) => anyhow::bail!(
                "release index has SQLite sidecar {}",
                Path::new(&sidecar).display()
            ),
        }
    }
    Ok(())
}
