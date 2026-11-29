//! In-memory and on-disk TTL cache for raw vendor responses.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Responses larger than this stay in memory only (73MB protocol payloads).
const MAX_DISK_BODY: usize = 5 * 1024 * 1024;
/// Two little-endian u64: fetched_at_ms, expires_at_ms.
const HEADER: usize = 16;
const MAX_MEM_ENTRIES: usize = 256;
/// Directory scans are expensive; prune every N cache writes instead of each.
const PRUNE_EVERY: u64 = 64;
/// Unique temp names across processes and between `Cache` instances.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct CacheConfig {
    pub dir: Option<PathBuf>,
    pub enabled: bool,
    pub max_mb: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            dir: None,
            enabled: true,
            max_mb: 256,
        }
    }
}

struct Entry {
    body: Vec<u8>,
    expires: Instant,
    seq: u64,
}

/// Never fails to construct: an unusable directory degrades to memory-only.
pub struct Cache {
    enabled: bool,
    dir: Option<PathBuf>,
    max_bytes: u64,
    mem: Mutex<HashMap<String, Entry>>,
    seq: AtomicU64,
    refresh: AtomicBool,
}

impl Cache {
    pub fn open(cfg: CacheConfig) -> Self {
        let dir = if cfg.enabled {
            cfg.dir.and_then(|d| match std::fs::create_dir_all(&d) {
                Ok(()) => Some(d),
                Err(err) => {
                    tracing::warn!(dir = %d.display(), %err, "cache directory unusable; using memory only");
                    None
                }
            })
        } else {
            None
        };
        Self {
            enabled: cfg.enabled,
            dir,
            max_bytes: cfg.max_mb.saturating_mul(1024 * 1024),
            mem: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(0),
            refresh: AtomicBool::new(false),
        }
    }

    pub fn disk_enabled(&self) -> bool {
        self.dir.is_some()
    }

    /// Skips reads (so the next request refetches) but keeps writing.
    pub fn set_refresh(&self, on: bool) {
        self.refresh.store(on, Ordering::Relaxed);
    }

    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        if !self.enabled || self.refresh.load(Ordering::Relaxed) {
            return None;
        }
        if let Ok(mut mem) = self.mem.lock() {
            if let Some(entry) = mem.get(key) {
                if entry.expires > Instant::now() {
                    return Some(entry.body.clone());
                }
                mem.remove(key);
            }
        }
        let dir = self.dir.as_ref()?;
        let path = path_for(dir, key);
        let raw = std::fs::read(&path).ok()?;
        if raw.len() < HEADER {
            return None;
        }
        let expires_ms = read_u64(&raw[8..16]);
        let now = now_ms();
        if now >= expires_ms {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        let body = raw[HEADER..].to_vec();
        if let Ok(mut mem) = self.mem.lock() {
            insert_mem(
                &mut mem,
                key,
                Entry {
                    body: body.clone(),
                    expires: Instant::now() + Duration::from_millis(expires_ms - now),
                    seq: self.seq.fetch_add(1, Ordering::Relaxed),
                },
            );
        }
        Some(body)
    }

    pub fn put(&self, key: &str, body: &[u8], ttl: Duration) {
        if !self.enabled || ttl.is_zero() {
            return;
        }
        let expires = Instant::now() + ttl;
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut mem) = self.mem.lock() {
            insert_mem(
                &mut mem,
                key,
                Entry {
                    body: body.to_vec(),
                    expires,
                    seq,
                },
            );
        }
        if body.len() > MAX_DISK_BODY {
            return;
        }
        let Some(dir) = self.dir.as_ref() else {
            return;
        };
        let path = path_for(dir, key);
        let mut raw = Vec::with_capacity(HEADER + body.len());
        raw.extend_from_slice(&now_ms().to_le_bytes());
        raw.extend_from_slice(&expires_ms(ttl).to_le_bytes());
        raw.extend_from_slice(body);
        let tmp = path.with_extension(format!(
            "{}-{}.tmp",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        if std::fs::write(&tmp, &raw).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        if seq.is_multiple_of(PRUNE_EVERY) {
            self.prune(dir);
        }
    }

    pub fn clear_expired(&self) {
        let Some(dir) = self.dir.as_ref() else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let now = now_ms();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("bin") {
                continue;
            }
            if let Ok(raw) = std::fs::read(&path) {
                if raw.len() >= HEADER && now >= read_u64(&raw[8..16]) {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    fn prune(&self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("bin"))
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                Some((meta.modified().ok()?, meta.len(), e.path()))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total <= self.max_bytes {
            return;
        }
        files.sort_by_key(|f| f.0);
        for (_, len, path) in files {
            if total <= self.max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

fn insert_mem(mem: &mut HashMap<String, Entry>, key: &str, entry: Entry) {
    if mem.len() >= MAX_MEM_ENTRIES && !mem.contains_key(key) {
        if let Some(oldest) = mem
            .iter()
            .min_by_key(|(_, e)| e.seq)
            .map(|(k, _)| k.clone())
        {
            mem.remove(&oldest);
        }
    }
    mem.insert(key.to_string(), entry);
}

fn path_for(dir: &Path, key: &str) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    dir.join(format!("{:016x}.bin", hasher.finish()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn expires_ms(ttl: Duration) -> u64 {
    now_ms().saturating_add(ttl.as_millis() as u64)
}

fn read_u64(bytes: &[u8]) -> u64 {
    let mut out = [0u8; 8];
    out.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn mem_cache() -> Cache {
        Cache::open(CacheConfig {
            dir: None,
            enabled: true,
            max_mb: 256,
        })
    }

    #[test]
    fn zero_ttl_entry_is_not_returned() {
        let c = mem_cache();
        c.put("k", b"v", Duration::ZERO);
        assert!(c.get("k").is_none());
    }

    #[test]
    fn unwritable_dir_falls_back_to_memory() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let c = Cache::open(CacheConfig {
            dir: Some(file.path().to_path_buf()),
            enabled: true,
            max_mb: 256,
        });
        c.put("k", b"v", Duration::from_secs(60));
        assert_eq!(c.get("k").as_deref(), Some(&b"v"[..]));
        assert!(!c.disk_enabled());
    }

    #[test]
    fn disk_cache_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = || CacheConfig {
            dir: Some(dir.path().to_path_buf()),
            enabled: true,
            max_mb: 256,
        };
        {
            let c = Cache::open(cfg());
            c.put("key", b"payload", Duration::from_secs(60));
            assert!(c.disk_enabled());
        }
        let c = Cache::open(cfg());
        assert_eq!(c.get("key").as_deref(), Some(&b"payload"[..]));
    }

    #[test]
    fn bodies_over_five_megabytes_are_not_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let c = Cache::open(CacheConfig {
            dir: Some(dir.path().to_path_buf()),
            enabled: true,
            max_mb: 256,
        });
        let big = vec![7u8; 6 * 1024 * 1024];
        c.put("big", &big, Duration::from_secs(60));
        assert_eq!(c.get("big").map(|b| b.len()), Some(big.len()));
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, 0);
    }

    #[test]
    fn clear_expired_removes_stale_files() {
        let dir = tempfile::tempdir().unwrap();
        let c = Cache::open(CacheConfig {
            dir: Some(dir.path().to_path_buf()),
            enabled: true,
            max_mb: 256,
        });
        c.put("stale", b"x", Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(10));
        c.clear_expired();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn refresh_skips_reads_but_keeps_writing() {
        let c = mem_cache();
        c.put("k", b"old", Duration::from_secs(60));
        c.set_refresh(true);
        assert!(c.get("k").is_none());
        c.put("k", b"new", Duration::from_secs(60));
        c.set_refresh(false);
        assert_eq!(c.get("k").as_deref(), Some(&b"new"[..]));
    }

    #[test]
    fn disabled_cache_stores_nothing() {
        let c = Cache::open(CacheConfig {
            dir: None,
            enabled: false,
            max_mb: 0,
        });
        c.put("k", b"v", Duration::from_secs(60));
        assert!(c.get("k").is_none());
    }
}

#[cfg(test)]
mod prune_tests {
    use super::*;

    fn bin_files(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("bin"))
            .collect()
    }

    fn total_bytes(dir: &Path) -> u64 {
        bin_files(dir)
            .iter()
            .filter_map(|path| std::fs::metadata(path).ok())
            .map(|meta| meta.len())
            .sum()
    }

    #[test]
    fn prune_runs_periodically_instead_of_on_every_put() {
        let dir = tempfile::tempdir().unwrap();
        let c = Cache::open(CacheConfig {
            dir: Some(dir.path().to_path_buf()),
            enabled: true,
            max_mb: 1,
        });
        let body = vec![0u8; 700 * 1024];
        c.put("a", &body, Duration::from_secs(60));
        c.put("b", &body, Duration::from_secs(60));
        assert_eq!(bin_files(dir.path()).len(), 2, "second put must not prune");

        for i in 0..63 {
            c.put(&format!("small-{i}"), b"x", Duration::from_secs(60));
        }
        assert!(
            total_bytes(dir.path()) <= 1024 * 1024,
            "periodic prune must bring the cache back under the limit"
        );
    }
}
