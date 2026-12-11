//! 可丢弃的影视读取缓存。与正式状态分开，损坏、过期和写入失败均不影响在线业务。
use crate::json::{StoreError, write_private_json};
use crate::scope::{digest, scope_digest};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_RECORD_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CACHE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 2048;

#[derive(Clone)]
pub struct MediaCache {
    directory: PathBuf,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl MediaCache {
    pub fn new(root: &Path, origin: &str, account: &str) -> Self {
        Self {
            directory: root.join("media-v1").join(scope_digest(&[origin, account])),
        }
    }

    fn path(&self, key: &[&str]) -> PathBuf {
        self.directory.join(format!("{}.json", scope_digest(key)))
    }

    pub fn load<T: DeserializeOwned>(&self, key: &[&str], maximum_age: Duration) -> Option<T> {
        let mut bytes = Vec::new();
        File::open(self.path(key))
            .ok()?
            .take(MAX_RECORD_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return None;
        }
        let record: Value = serde_json::from_slice(&bytes).ok()?;
        let saved = record.get("saved")?.as_u64()?;
        if record.get("version")?.as_u64()? != 1
            || now().checked_sub(saved)? > maximum_age.as_secs()
        {
            return None;
        }
        let value = record.get("value")?;
        if record.get("sha256")?.as_str()? != digest(&serde_json::to_vec(value).ok()?) {
            return None;
        }
        serde_json::from_value(value.clone()).ok()
    }

    pub fn save<T: Serialize>(&self, key: &[&str], value: &T) -> Result<(), StoreError> {
        let value = serde_json::to_value(value)?;
        let encoded = serde_json::to_vec(&value)?;
        if encoded.len() as u64 > MAX_RECORD_BYTES / 2 {
            return Ok(());
        }
        write_private_json(
            &self.path(key),
            &serde_json::json!({
                "version": 1, "saved": now(), "sha256": digest(&encoded), "value": value,
            }),
        )?;
        self.prune();
        Ok(())
    }

    /// 只回收本缓存目录里生成的普通文件，不接触正式数据；缓存大小不属于业务账户配额。
    fn prune(&self) {
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        let mut files: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                let name = entry.file_name();
                let name = name.to_str()?;
                let stem = name.strip_suffix(".json")?;
                if !entry.file_type().ok()?.is_file()
                    || name.len() != 69
                    || !stem.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return None;
                }
                Some((metadata.modified().ok()?, metadata.len(), entry.path()))
            })
            .collect();
        files.sort_by_key(|file| file.0);
        let mut bytes: u64 = files.iter().map(|file| file.1).sum();
        let mut count = files.len();
        for (_, size, path) in files {
            if bytes <= MAX_CACHE_BYTES && count <= MAX_FILES {
                break;
            }
            if fs::remove_file(path).is_ok() {
                bytes = bytes.saturating_sub(size);
                count = count.saturating_sub(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn survives_reopening_and_isolates_origin_account_and_query() {
        let dir = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(dir.path(), "https://a.example", "one");
        let key = ["list", "shared", "movie:1"];
        cache.save(&key, &vec!["影片"]).unwrap();
        let reopened = MediaCache::new(dir.path(), "https://a.example", "one");
        assert_eq!(
            reopened.load::<Vec<String>>(&key, Duration::from_secs(60)),
            Some(vec!["影片".into()])
        );
        for other in [
            MediaCache::new(dir.path(), "https://b.example", "one"),
            MediaCache::new(dir.path(), "https://a.example", "two"),
        ] {
            assert!(other.load::<Value>(&key, Duration::from_secs(60)).is_none());
        }
        assert!(
            cache
                .load::<Value>(&["list", "shared", "movie:2"], Duration::from_secs(60))
                .is_none()
        );
    }
    #[test]
    fn corruption_and_expiry_are_cache_misses() {
        let dir = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(dir.path(), "https://a.example", "one");
        let key = ["image", "../../outside", "200"];
        cache.save(&key, &"data:image/png;base64,YQ==").unwrap();
        let path = cache.path(&key);
        assert!(path.starts_with(&cache.directory));
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["value"] = Value::String("changed".into());
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(
            cache
                .load::<String>(&key, Duration::from_secs(60))
                .is_none()
        );
        cache.save(&key, &"original").unwrap();
        record = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["saved"] = Value::from(0);
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(
            cache
                .load::<String>(&key, Duration::from_secs(60))
                .is_none()
        );
    }
}
