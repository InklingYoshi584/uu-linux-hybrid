// Only IDs are durable. Resolve names and images against the currently active catalog.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use crate::components::trusted_dir;

const LIMIT: usize = 8;

pub fn record(id: &str) -> io::Result<()> {
    change(&crate::config::get()?.state_dir, id, true)
}

pub fn list(root: &Path) -> io::Result<Vec<String>> {
    let path = root.join("recent.json");
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        other => other?,
    };
    let mut ids: Vec<String> = serde_json::from_reader(file.take(16384))
        .map_err(|e| io::Error::new(e.io_error_kind().unwrap_or(io::ErrorKind::InvalidData), e))?;
    ids.truncate(LIMIT);
    Ok(ids)
}

pub fn change(root: &Path, id: &str, add: bool) -> io::Result<()> {
    let root = trusted_dir(root)?;
    let lock = File::open(&root)?;
    lock.lock()?;
    let mut ids = match list(&root) {
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Vec::new(),
        result => result?,
    };
    ids.retain(|item| item != id);
    if add {
        ids.insert(0, id.to_owned());
    }
    ids.truncate(LIMIT);
    let tmp = root.join(".recent.tmp");
    if tmp.try_exists()? {
        fs::remove_file(&tmp)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec(&ids)?)?;
    file.sync_all()?;
    fs::rename(tmp, root.join("recent.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_is_bounded_unique_and_independent_of_components() {
        let dir = crate::components::test_scratch("recent");
        let path = &dir.0;
        fs::write(path.join("recent.json"), b"broken").unwrap();
        for n in 0..10 {
            change(path, &n.to_string(), true).unwrap();
        }
        change(path, "4", true).unwrap();
        assert_eq!(
            list(path).unwrap(),
            ["4", "9", "8", "7", "6", "5", "3", "2"]
        );
        change(path, "4", false).unwrap();
        assert_eq!(list(path).unwrap(), ["9", "8", "7", "6", "5", "3", "2"]);
    }
}
