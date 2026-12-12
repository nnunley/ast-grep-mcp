//! Bounded in-memory store for replace previews.

use sha2::{Digest, Sha256};
use similar::TextDiff;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MAX_PREVIEWS: usize = 32;
pub const STORE_BYTE_LIMIT: usize = 64 * 1024 * 1024;
pub const PAGE_BYTE_BUDGET: usize = 16 * 1024 * 1024;
pub const PREVIEW_TTL: Duration = Duration::from_secs(30 * 60);

const URI_PREFIX: &str = "ast-grep://preview/";

#[derive(Debug, Clone)]
pub struct PreviewFile {
    pub path: String,
    pub original: String,
    pub original_hash: String,
    pub new_content: String,
    pub changes: usize,
}

impl PreviewFile {
    /// Bytes held by this file: original plus new content.
    pub fn stored_bytes(&self) -> usize {
        self.original.len() + self.new_content.len()
    }
}

#[derive(Debug, Clone)]
pub struct Preview {
    pub id: String,
    pub created: Instant,
    pub files: Vec<PreviewFile>,
}

impl Preview {
    pub fn stored_bytes(&self) -> usize {
        self.files.iter().map(PreviewFile::stored_bytes).sum()
    }

    fn expired_at(&self, now: Instant) -> bool {
        self.created + PREVIEW_TTL <= now
    }
}

/// Previews, oldest first.
#[derive(Default)]
pub struct PreviewStore {
    previews: Mutex<VecDeque<Preview>>,
}

impl PreviewStore {
    pub fn insert(&self, files: Vec<PreviewFile>) -> String {
        self.insert_at(files, Instant::now())
    }

    pub fn insert_at(&self, files: Vec<PreviewFile>, now: Instant) -> String {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let preview = Preview {
            id: id.clone(),
            created: now,
            files,
        };
        let mut previews = self.previews.lock().unwrap();
        previews.retain(|p| !p.expired_at(now));
        let mut total: usize = previews.iter().map(Preview::stored_bytes).sum();
        total += preview.stored_bytes();
        while !previews.is_empty()
            && (previews.len() + 1 > MAX_PREVIEWS || total > STORE_BYTE_LIMIT)
        {
            if let Some(oldest) = previews.pop_front() {
                total -= oldest.stored_bytes();
            }
        }
        previews.push_back(preview);
        id
    }

    pub fn get(&self, id: &str) -> Option<Preview> {
        self.get_at(id, Instant::now())
    }

    pub fn get_at(&self, id: &str, now: Instant) -> Option<Preview> {
        let previews = self.previews.lock().unwrap();
        previews
            .iter()
            .find(|p| p.id == id && !p.expired_at(now))
            .cloned()
    }

    pub fn remove(&self, id: &str) -> Option<Preview> {
        let mut previews = self.previews.lock().unwrap();
        let index = previews.iter().position(|p| p.id == id)?;
        previews.remove(index)
    }

    /// Unexpired previews, oldest first.
    pub fn live(&self) -> Vec<Preview> {
        let now = Instant::now();
        let previews = self.previews.lock().unwrap();
        previews
            .iter()
            .filter(|p| !p.expired_at(now))
            .cloned()
            .collect()
    }
}

impl PreviewStore {
    /// Unexpired previews, oldest first, as (id, [(path, changes)]); no file content.
    pub fn live_listing(&self) -> Vec<(String, Vec<(String, usize)>)> {
        let now = Instant::now();
        let previews = self.previews.lock().unwrap();
        previews
            .iter()
            .filter(|p| !p.expired_at(now))
            .map(|p| {
                let files = p
                    .files
                    .iter()
                    .map(|f| (f.path.clone(), f.changes))
                    .collect();
                (p.id.clone(), files)
            })
            .collect()
    }
}

pub fn content_hash(text: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(text.as_bytes())))
}

pub fn preview_uri(id: &str) -> String {
    format!("{URI_PREFIX}{id}")
}

pub fn file_uri(id: &str, n: usize) -> String {
    format!("{URI_PREFIX}{id}/{n}")
}

/// Accepts exactly `ast-grep://preview/{id}` or `ast-grep://preview/{id}/{n}`.
pub fn parse_preview_uri(uri: &str) -> Option<(String, Option<usize>)> {
    let rest = uri.strip_prefix(URI_PREFIX)?;
    let (id, n) = match rest.split_once('/') {
        Some((id, n)) => {
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (id, Some(n.parse().ok()?))
        }
        None => (rest, None),
    };
    if id.is_empty() {
        return None;
    }
    Some((id.to_string(), n))
}

pub fn unified_diff(path: &str, original: &str, new: &str) -> String {
    TextDiff::from_lines(original, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

pub fn expired_message(id: &str) -> String {
    format!(
        "Preview `{id}` has expired or never existed. Run the dry run again to get a new preview."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn file(path: &str, bytes: usize) -> PreviewFile {
        PreviewFile {
            path: path.into(),
            original: "a".repeat(bytes / 2),
            original_hash: String::new(),
            new_content: "b".repeat(bytes / 2),
            changes: 1,
        }
    }

    #[test]
    fn test_live_listing_gives_paths_and_counts_oldest_first_skipping_expired() {
        let store = PreviewStore::default();
        let stale = Instant::now() - PREVIEW_TTL - Duration::from_secs(1);
        store.insert_at(vec![file("old", 2)], stale);
        let first = store.insert(vec![file("a", 2), file("b", 2)]);
        let second = store.insert(vec![file("c", 2)]);
        assert_eq!(
            store.live_listing(),
            vec![
                (first, vec![("a".to_string(), 1), ("b".to_string(), 1)]),
                (second, vec![("c".to_string(), 1)]),
            ]
        );
    }

    #[test]
    fn test_evicts_oldest_beyond_count() {
        let store = PreviewStore::default();
        let first = store.insert(vec![file("a", 2)]);
        for _ in 0..MAX_PREVIEWS {
            store.insert(vec![file("a", 2)]);
        }
        assert!(store.get(&first).is_none());
        assert_eq!(store.live().len(), MAX_PREVIEWS);
    }

    #[test]
    fn test_evicts_oldest_beyond_bytes() {
        let store = PreviewStore::default();
        let first = store.insert(vec![file("a", PAGE_BYTE_BUDGET)]);
        for _ in 0..4 {
            store.insert(vec![file("a", PAGE_BYTE_BUDGET)]);
        }
        assert!(store.get(&first).is_none());
        assert!(
            store
                .live()
                .iter()
                .map(Preview::stored_bytes)
                .sum::<usize>()
                <= STORE_BYTE_LIMIT
        );
    }

    #[test]
    fn test_expires_after_ttl() {
        let store = PreviewStore::default();
        let t0 = Instant::now();
        let id = store.insert_at(vec![file("a", 2)], t0);
        assert!(
            store
                .get_at(&id, t0 + PREVIEW_TTL - Duration::from_secs(1))
                .is_some()
        );
        assert!(
            store
                .get_at(&id, t0 + PREVIEW_TTL + Duration::from_secs(1))
                .is_none()
        );
    }

    #[test]
    fn test_uri_round_trip() {
        assert_eq!(
            parse_preview_uri(&file_uri("abc", 3)),
            Some(("abc".into(), Some(3)))
        );
        assert_eq!(
            parse_preview_uri(&preview_uri("abc")),
            Some(("abc".into(), None))
        );
        assert_eq!(parse_preview_uri("ast-grep://preview/abc/x"), None);
        assert_eq!(parse_preview_uri("file:///etc/passwd"), None);
        assert_eq!(parse_preview_uri("ast-grep://preview/"), None);
        assert_eq!(parse_preview_uri("ast-grep://preview//3"), None);
        assert_eq!(parse_preview_uri("ast-grep://preview/abc/3/4"), None);
        assert_eq!(parse_preview_uri("ast-grep://preview/abc/"), None);
    }

    #[test]
    fn test_unified_diff_shows_change() {
        let diff = unified_diff("src/a.js", "x\nconsole.log(1);\n", "x\nlogger.log(1);\n");
        assert!(diff.contains("--- a/src/a.js") && diff.contains("+++ b/src/a.js"));
        assert!(diff.contains("-console.log(1);") && diff.contains("+logger.log(1);"));
    }

    #[test]
    fn test_ids_are_distinct_hex() {
        let store = PreviewStore::default();
        let (a, b) = (store.insert(vec![]), store.insert(vec![]));
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_content_hash_format_and_remove() {
        assert_eq!(
            content_hash("abc"),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let store = PreviewStore::default();
        let id = store.insert(vec![file("a", 2)]);
        assert!(store.remove(&id).is_some());
        assert!(store.get(&id).is_none());
        assert!(expired_message(&id).contains(&id));
    }
}
