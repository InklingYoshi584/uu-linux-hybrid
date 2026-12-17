// Official catalog images only. Downloads share a four-slot budget and a per-key gate.
use crate::components::trusted_dir;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, RwLock},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{Mutex, Semaphore};

const CAPACITY: u64 = 256 * 1024 * 1024;
const MAX_IMAGE: u64 = 4 * 1024 * 1024;
static STORAGE: RwLock<()> = RwLock::new(());
type Picture = (&'static str, Vec<u8>);
type Failure = Option<(String, Instant)>;

#[derive(Clone)]
pub struct Images {
    root: PathBuf,
    jobs: Arc<Semaphore>,
    gates: Arc<Vec<Arc<Mutex<Failure>>>>,
}

pub fn allowed(url: &str) -> bool {
    let Some(name) = url
        .strip_prefix("https://uu.fp.ps.netease.com/file/")
        .or_else(|| url.strip_prefix("https://uum.fp.ps.netease.com/file/"))
    else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 180
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Images {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            jobs: Arc::new(Semaphore::new(4)),
            gates: Arc::new((0..256).map(|_| Arc::new(Mutex::new(None))).collect()),
        }
    }

    pub async fn get(&self, url: String) -> io::Result<Picture> {
        self.load(url, download).await
    }

    async fn load(
        &self,
        url: String,
        fetch: impl FnOnce(&str) -> io::Result<Vec<u8>> + Send + 'static,
    ) -> io::Result<Picture> {
        if !allowed(&url) {
            return Err(io::Error::other("无效的图片地址"));
        }
        let hash = openssl::sha::sha256(url.as_bytes());
        let key: String = hash.iter().map(|v| format!("{v:02x}")).collect();
        let mut gate = self.gates[hash[0] as usize].clone().lock_owned().await;
        if gate
            .as_ref()
            .is_some_and(|(last, time)| last == &key && time.elapsed() < Duration::from_secs(60))
        {
            return Err(io::Error::other("图片暂时不可用"));
        }
        let permit = self.jobs.clone().acquire_owned().await.unwrap();
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _storage = STORAGE.read().unwrap();
            let root = trusted_dir(&root)?;
            let path = root.join(&key);
            if let Ok(data) = read(&path)
                && let Some(mime) = format_of(&data)
            {
                return Ok((mime, data));
            }
            let result = fetch(&url).and_then(|data| {
                let mime = format_of(&data).ok_or_else(|| io::Error::other("无效的图片格式"))?;
                Ok((mime, data))
            });
            match &result {
                Ok((_, data)) => {
                    *gate = None;
                    if let Err(e) = save(&root, &path, data, CAPACITY) {
                        tracing::warn!(reason = %e, "保存游戏图片失败");
                    }
                }
                Err(_) => *gate = Some((key, Instant::now())),
            }
            result
        })
        .await?
    }
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?
        .take(MAX_IMAGE + 1)
        .read_to_end(&mut data)?;
    Ok(data)
}

fn format_of(data: &[u8]) -> Option<&'static str> {
    if data.len() as u64 > MAX_IMAGE {
        return None;
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.ends_with(b"IEND\xaeB`\x82") {
        Some("image/png")
    } else if data.starts_with(b"\xff\xd8\xff") && data.ends_with(b"\xff\xd9") {
        Some("image/jpeg")
    } else {
        None
    }
}

fn download(url: &str) -> io::Result<Vec<u8>> {
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--connect-timeout",
            "4",
            "--max-time",
            "12",
            "--max-filesize",
            &MAX_IMAGE.to_string(),
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut data = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(MAX_IMAGE + 1)
        .read_to_end(&mut data);
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err(io::Error::other("图片下载失败"));
    }
    Ok(data)
}

fn entries(root: &Path) -> io::Result<Vec<(SystemTime, PathBuf, u64)>> {
    let mut items = vec![];
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.len() != 64 || !name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit) {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.is_file() {
            items.push((meta.modified()?, entry.path(), meta.len()));
        }
    }
    Ok(items)
}

fn save(root: &Path, path: &Path, data: &[u8], capacity: u64) -> io::Result<()> {
    let lock = File::open(root)?;
    lock.lock()?;
    let mut items = entries(root)?;
    let mut total = items.iter().map(|v| v.2).sum::<u64>() + data.len() as u64;
    if total > capacity {
        items.sort_unstable_by_key(|v| v.0);
        for (_, old, bytes) in items {
            fs::remove_file(old)?;
            total -= bytes;
            if total <= capacity {
                break;
            }
        }
    }
    let tmp = root.join(".image.tmp");
    if tmp.try_exists()? {
        fs::remove_file(&tmp)?;
    }
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?
        .write_all(data)?;
    fs::rename(tmp, path)
}

pub fn usage(root: &Path) -> io::Result<(usize, u64)> {
    if !root.try_exists()? {
        return Ok((0, 0));
    }
    let root = trusted_dir(root)?;
    let lock = File::open(&root)?;
    lock.lock_shared()?;
    let items = entries(&root)?;
    Ok((items.len(), items.iter().map(|v| v.2).sum()))
}

pub fn clear(root: &Path) -> io::Result<()> {
    let _guard = STORAGE.write().unwrap();
    if !root.try_exists()? {
        return Ok(());
    }
    let root = trusted_dir(root)?;
    let lock = File::open(&root)?;
    lock.lock()?;
    for (_, path, _) in entries(&root)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    const URL: &str = "https://uu.fp.ps.netease.com/file/test.png";
    const JPG: &[u8] = b"\xff\xd8\xffsample\xff\xd9";

    #[tokio::test]
    async fn requests_share_one_download_and_reuse_files_after_restart() {
        let temp = crate::components::test_scratch("images");
        let images = Images::new(temp.0.clone());
        let count = Arc::new(AtomicUsize::new(0));
        let mut tasks = vec![];
        for _ in 0..12 {
            let count = count.clone();
            let images = images.clone();
            tasks.push(tokio::spawn(async move {
                images
                    .load(URL.into(), move |_| {
                        count.fetch_add(1, Ordering::Relaxed);
                        Ok(JPG.to_vec())
                    })
                    .await
                    .unwrap()
            }));
        }
        for task in tasks {
            assert_eq!(task.await.unwrap().1, JPG);
        }
        Images::new(temp.0.clone())
            .load(URL.into(), |_| panic!("cache miss"))
            .await
            .unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert_eq!(usage(&temp.0).unwrap(), (1, JPG.len() as u64));
        fs::write(temp.0.join("other"), b"keep").unwrap();
        clear(&temp.0).unwrap();
        assert_eq!(usage(&temp.0).unwrap(), (0, 0));
        assert!(temp.0.join("other").exists());
    }

    #[tokio::test]
    async fn rejects_untrusted_sources_and_throttles_failed_downloads() {
        for url in [
            "http://uu.fp.ps.netease.com/file/a",
            "https://uu.fp.ps.netease.com/file/../a",
            "https://uu.fp.ps.netease.com.invalid/file/a",
            "https://uu.fp.ps.netease.com/file/x?q=1",
        ] {
            assert!(!allowed(url));
        }
        let temp = crate::components::test_scratch("reject-image");
        let images = Images::new(temp.0.clone());
        assert!(
            images
                .load(URL.into(), |_| Ok(b"<html>".to_vec()))
                .await
                .is_err()
        );
        assert!(
            images
                .load(URL.into(), |_| panic!("early retry"))
                .await
                .is_err()
        );
        assert_eq!(usage(&temp.0).unwrap(), (0, 0));
    }

    #[test]
    fn prunes_old_files_only() {
        let root = crate::components::test_scratch("prune");
        let a = root.0.join("a".repeat(64));
        let b = root.0.join("b".repeat(64));
        save(&root.0, &a, JPG, 12).unwrap();
        save(&root.0, &b, JPG, 12).unwrap();
        assert!(!a.exists() && b.exists());
    }
}
