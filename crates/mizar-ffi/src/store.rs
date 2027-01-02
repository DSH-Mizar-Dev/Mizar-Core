//! JSON bridge for the 1.0.4 on-disk stores.
//!
//! The shell still owns asset bytes and image decoding. Index encoding,
//! bundle matching, LRU ordering, and path components run here so iOS and
//! Android agree on one implementation.

use std::path::Path;
use std::sync::Mutex;

/// One in-memory sent-media index. Parsing and encoding happen on mutation,
/// never on each view lookup.
#[derive(uniffi::Object)]
pub struct SentMediaIndex {
    pub(crate) bundles: Mutex<Vec<mizar_store::SentMediaBundle>>,
}

impl SentMediaIndex {
    pub(crate) fn from_bundles(bundles: Vec<mizar_store::SentMediaBundle>) -> Self {
        Self {
            bundles: Mutex::new(bundles),
        }
    }
}

/// Load `index.json` as a JSON array. Missing or unreadable is `[]`, matching
/// the Swift store's first-launch and corrupt-file fallback.
pub(crate) fn sent_media_load_index_json(root: &str) -> String {
    match mizar_store::load_sent_media_index(Path::new(root)) {
        Ok(bundles) => {
            mizar_store::encode_sent_media_index(&bundles).unwrap_or_else(|_| "[]".to_string())
        }
        Err(_) => "[]".to_string(),
    }
}

/// Validate and atomically write `index.json` with sorted keys.
pub(crate) fn sent_media_save_index(root: &str, bundles_json: &str) -> Result<(), ()> {
    let bundles = mizar_store::decode_sent_media_index(bundles_json).map_err(|_| ())?;
    mizar_store::store_sent_media_index(Path::new(root), &bundles).map_err(|_| ())
}

/// Bundles matching one session and prompt text, oldest first.
pub(crate) fn sent_media_bundles_matching_json(
    bundles_json: &str,
    text: &str,
    session_id: &str,
) -> Result<String, ()> {
    let bundles = mizar_store::decode_sent_media_index(bundles_json).map_err(|_| ())?;
    let matched: Vec<mizar_store::SentMediaBundle> =
        mizar_store::bundles_matching(&bundles, text, session_id)
            .into_iter()
            .cloned()
            .collect();
    mizar_store::encode_sent_media_index(&matched).map_err(|_| ())
}

/// One bundle counted from the newest match, or `null`.
pub(crate) fn sent_media_bundle_matching_json(
    bundles_json: &str,
    text: &str,
    session_id: &str,
    occurrence_from_end: i64,
) -> Result<String, ()> {
    let bundles = mizar_store::decode_sent_media_index(bundles_json).map_err(|_| ())?;
    match mizar_store::bundle_matching(&bundles, text, session_id, occurrence_from_end) {
        Some(bundle) => mizar_store::encode_sent_media_bundle(bundle).map_err(|_| ()),
        None => Ok("null".to_string()),
    }
}

/// Index of the bundle LRU removes first, or `-1` when empty.
pub(crate) fn sent_media_oldest_index(bundles_json: &str) -> Result<i64, ()> {
    let bundles = mizar_store::decode_sent_media_index(bundles_json).map_err(|_| ())?;
    Ok(mizar_store::oldest_bundle_index(&bundles)
        .map(|index| index as i64)
        .unwrap_or(-1))
}

/// Trimmed prompt key shown in the conversation.
pub(crate) fn sent_media_prompt_key(text: &str) -> String {
    mizar_store::prompt_key(text)
}

/// True when the operator typed no words.
pub(crate) fn sent_media_is_media_only(raw_user_text: &str) -> bool {
    mizar_store::is_media_only_placeholder(raw_user_text)
}

/// Safe directory component for one session.
pub(crate) fn sent_media_component(session_id: &str) -> String {
    mizar_store::sent_media_component_name(session_id)
}

/// Last path piece for a stored asset file.
pub(crate) fn sent_media_file_name(file_name: &str) -> String {
    mizar_store::sent_media_file_name(file_name)
}

/// `{directory}/{sanitized session id}.json`.
pub(crate) fn conversation_path(directory: &str, session_id: &str) -> String {
    mizar_store::conversation_file_path(Path::new(directory), session_id)
        .to_string_lossy()
        .into_owned()
}

/// One conversation JSON, or `null` when missing or unreadable.
pub(crate) fn conversation_load_json(directory: &str, session_id: &str) -> String {
    match mizar_store::load_conversation(Path::new(directory), session_id) {
        Ok(Some(conversation)) => conversation
            .to_json()
            .unwrap_or_else(|_| "null".to_string()),
        _ => "null".to_string(),
    }
}

/// Validate and atomically write one conversation JSON.
pub(crate) fn conversation_store_json(
    directory: &str,
    session_id: &str,
    conversation_json: &str,
) -> Result<(), ()> {
    let conversation =
        mizar_store::CachedConversation::from_json(conversation_json).map_err(|_| ())?;
    if conversation.session_id != session_id {
        return Err(());
    }
    mizar_store::store_conversation(Path::new(directory), &conversation).map_err(|_| ())
}

/// Next backoff delay in seconds for one attempt and random draw.
pub(crate) fn backoff_next_delay(
    steps: Vec<f64>,
    jitter: f64,
    attempt: u32,
    random: f64,
) -> Result<f64, ()> {
    if steps.is_empty() {
        return Err(());
    }
    let mut backoff = mizar_runtime::Backoff::new(steps, jitter);
    // Walk the schedule to the current attempt so the result matches the
    // runtime state machine without exposing its counter.
    let mut delay = 0.0;
    for _ in 0..=attempt {
        delay = backoff.next_delay(|| random);
    }
    Ok(delay)
}

/// Clamp a jitter fraction into `[0, 0.99]`.
pub(crate) fn backoff_clamped_jitter(jitter: f64) -> f64 {
    jitter.clamp(0.0, 0.99)
}

fn preview_key(host_id: &str, session_id: &str, path: &str) -> mizar_store::PreviewCacheKey {
    mizar_store::PreviewCacheKey {
        host_id: host_id.to_string(),
        session_id: session_id.to_string(),
        path: path.to_string(),
    }
}

/// Where a preview file lives for one key.
pub(crate) fn preview_file_path(
    directory: &str,
    host_id: &str,
    session_id: &str,
    path: &str,
) -> String {
    let key = preview_key(host_id, session_id, path);
    mizar_store::preview_file_path(Path::new(directory), &key)
        .to_string_lossy()
        .into_owned()
}

/// Session folder under the preview cache.
pub(crate) fn preview_session_directory(
    directory: &str,
    host_id: &str,
    session_id: &str,
) -> String {
    let file =
        mizar_store::preview_file_path(Path::new(directory), &preview_key(host_id, session_id, ""));
    file.parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_else(|| directory.to_string())
}

/// Sidecar metadata JSON, or `null` when absent or unreadable.
pub(crate) fn preview_load_entry_json(
    directory: &str,
    host_id: &str,
    session_id: &str,
    path: &str,
) -> String {
    let key = preview_key(host_id, session_id, path);
    match mizar_store::load_preview_entry(Path::new(directory), &key) {
        Ok(Some(entry)) => entry.to_json().unwrap_or_else(|_| "null".to_string()),
        _ => "null".to_string(),
    }
}

/// Write sidecar metadata JSON.
pub(crate) fn preview_store_entry_json(
    directory: &str,
    host_id: &str,
    session_id: &str,
    path: &str,
    entry_json: &str,
) -> Result<(), ()> {
    let key = preview_key(host_id, session_id, path);
    let entry = mizar_store::PreviewCacheEntry::from_json(entry_json).map_err(|_| ())?;
    mizar_store::store_preview_entry(Path::new(directory), &key, &entry).map_err(|_| ())
}

/// `{directory}/{host}/{session}.json`.
pub(crate) fn stash_path(directory: &str, host_id: &str, session_id: &str) -> String {
    mizar_store::stash_path(Path::new(directory), host_id, session_id)
        .to_string_lossy()
        .into_owned()
}

/// `{directory}/{host}` folder that holds one computer's stash files.
pub(crate) fn stash_host_directory(directory: &str, host_id: &str) -> String {
    mizar_store::stash_path(Path::new(directory), host_id, "")
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_else(|| directory.to_string())
}

/// Records JSON for one session; missing or unreadable is `[]`.
pub(crate) fn stash_load_json(directory: &str, host_id: &str, session_id: &str) -> String {
    match mizar_store::load_stash(Path::new(directory), host_id, session_id) {
        Ok(records) => mizar_store::encode_stash(&records).unwrap_or_else(|_| "[]".to_string()),
        Err(_) => "[]".to_string(),
    }
}

/// Validate and atomically write one session's stash records.
pub(crate) fn stash_store_json(
    directory: &str,
    host_id: &str,
    session_id: &str,
    records_json: &str,
) -> Result<(), ()> {
    let records = mizar_store::decode_stash(records_json).map_err(|_| ())?;
    mizar_store::store_stash(Path::new(directory), host_id, session_id, &records).map_err(|_| ())
}

fn lock_index(
    index: &SentMediaIndex,
) -> std::sync::MutexGuard<'_, Vec<mizar_store::SentMediaBundle>> {
    index
        .bundles
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

/// Load `index.json` into a fresh in-memory index.
pub(crate) fn index_load(root: &str) -> SentMediaIndex {
    let bundles = mizar_store::load_sent_media_index(Path::new(root)).unwrap_or_default();
    SentMediaIndex::from_bundles(bundles)
}

pub(crate) fn index_all_json(index: &SentMediaIndex) -> String {
    let bundles = lock_index(index);
    mizar_store::encode_sent_media_index(&bundles).unwrap_or_else(|_| "[]".to_string())
}

pub(crate) fn index_append_json(index: &SentMediaIndex, bundle_json: &str) -> Result<(), ()> {
    let bundle = mizar_store::decode_sent_media_bundle(bundle_json).map_err(|_| ())?;
    lock_index(index).push(bundle);
    Ok(())
}

pub(crate) fn index_remove_at_json(index: &SentMediaIndex, position: i64) -> Result<String, ()> {
    let mut bundles = lock_index(index);
    if position < 0 || position as usize >= bundles.len() {
        return Err(());
    }
    let removed = bundles.remove(position as usize);
    mizar_store::encode_sent_media_bundle(&removed).map_err(|_| ())
}

pub(crate) fn index_remove_id(index: &SentMediaIndex, id: &str) -> Result<(), ()> {
    let mut bundles = lock_index(index);
    bundles.retain(|bundle| !bundle.id.eq_ignore_ascii_case(id));
    Ok(())
}

pub(crate) fn index_clear(index: &SentMediaIndex) {
    lock_index(index).clear();
}

pub(crate) fn index_save(index: &SentMediaIndex, root: &str) -> Result<(), ()> {
    let bundles = lock_index(index);
    mizar_store::store_sent_media_index(Path::new(root), &bundles).map_err(|_| ())
}

pub(crate) fn index_bundles_matching_json(
    index: &SentMediaIndex,
    text: &str,
    session_id: &str,
) -> String {
    let bundles = lock_index(index);
    let matched: Vec<mizar_store::SentMediaBundle> =
        mizar_store::bundles_matching(&bundles, text, session_id)
            .into_iter()
            .cloned()
            .collect();
    mizar_store::encode_sent_media_index(&matched).unwrap_or_else(|_| "[]".to_string())
}

pub(crate) fn index_bundle_matching_json(
    index: &SentMediaIndex,
    text: &str,
    session_id: &str,
    occurrence_from_end: i64,
) -> String {
    let bundles = lock_index(index);
    match mizar_store::bundle_matching(&bundles, text, session_id, occurrence_from_end) {
        Some(bundle) => {
            mizar_store::encode_sent_media_bundle(bundle).unwrap_or_else(|_| "null".to_string())
        }
        None => "null".to_string(),
    }
}

pub(crate) fn index_oldest_index(index: &SentMediaIndex) -> i64 {
    let bundles = lock_index(index);
    mizar_store::oldest_bundle_index(&bundles)
        .map(|position| position as i64)
        .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = r#"[
        {
            "id":"AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
            "sessionId":"s1",
            "promptKey":"look",
            "isMediaOnlyPlaceholder":false,
            "createdAt":800000000,
            "items":[{
                "id":"11111111-2222-3333-4444-555555555555",
                "isImage":true,
                "name":"a.jpg",
                "mediaType":"image/jpeg",
                "byteSize":120,
                "pixelWidth":10,
                "pixelHeight":20,
                "displayFileName":"a-display.jpg",
                "thumbnailFileName":"a-thumb.jpg"
            }]
        },
        {
            "id":"BBBBBBBB-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
            "sessionId":"s1",
            "promptKey":"look",
            "isMediaOnlyPlaceholder":false,
            "createdAt":800000100,
            "items":[]
        }
    ]"#;

    #[test]
    fn matching_and_oldest_follow_the_index() {
        let all = sent_media_bundles_matching_json(INDEX, " look ", "s1").expect("match");
        assert!(all.contains("AAAAAAAA"));
        assert!(all.contains("BBBBBBBB"));
        let newest = sent_media_bundle_matching_json(INDEX, "look", "s1", 0).expect("bundle");
        assert!(newest.contains("BBBBBBBB"));
        let oldest = sent_media_bundle_matching_json(INDEX, "look", "s1", 1).expect("bundle");
        assert!(oldest.contains("AAAAAAAA"));
        assert_eq!(
            sent_media_bundle_matching_json(INDEX, "look", "other", 0).expect("bundle"),
            "null"
        );
        assert_eq!(sent_media_oldest_index(INDEX).expect("oldest"), 0);
        assert_eq!(sent_media_oldest_index("[]").expect("oldest"), -1);
    }

    #[test]
    fn index_round_trips_on_disk() {
        let root = std::env::temp_dir().join(format!(
            "mizar-ffi-store-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or(0)
        ));
        sent_media_save_index(root.to_string_lossy().as_ref(), INDEX).expect("save");
        let loaded = sent_media_load_index_json(root.to_string_lossy().as_ref());
        assert!(loaded.contains("AAAAAAAA"));
        assert_eq!(sent_media_oldest_index(&loaded).expect("oldest"), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stateful_index_keeps_one_parse_and_matches() {
        let index = crate::SentMediaIndex::load("/nonexistent-mizar-index-test".to_string());
        assert_eq!(index.oldest_index(), -1);
        let bundle = r#"{
            "id":"AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
            "sessionId":"s1",
            "promptKey":"look",
            "isMediaOnlyPlaceholder":false,
            "createdAt":800000000,
            "items":[]
        }"#;
        index.append_json(bundle.to_string()).expect("append");
        assert_eq!(index.oldest_index(), 0);
        assert!(index.all_json().contains("AAAAAAAA"));
        assert!(index
            .bundle_matching_json("look".into(), "s1".into(), 0)
            .contains("AAAAAAAA"));
        assert_eq!(
            index.bundle_matching_json("miss".into(), "s1".into(), 0),
            "null"
        );
        let removed = index.remove_at_json(0).expect("remove");
        assert!(removed.contains("AAAAAAAA"));
        assert_eq!(index.oldest_index(), -1);
    }

    #[test]
    fn conversation_index_round_trips() {
        let root = std::env::temp_dir().join(format!(
            "mizar-ffi-conv-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or(0)
        ));
        let root_text = root.to_string_lossy().into_owned();
        assert_eq!(conversation_load_json(&root_text, "s"), "null");
        assert!(conversation_path(&root_text, "a/b").ends_with("a_b.json"));
        let json = r#"{"sessionId":"s","items":[],"syncedAt":800000000,"hasMore":false}"#;
        conversation_store_json(&root_text, "s", json).expect("store");
        let loaded = conversation_load_json(&root_text, "s");
        assert!(loaded.contains("sessionId"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backoff_formula_follows_the_schedule() {
        assert_eq!(
            backoff_next_delay(vec![0.5, 1.0, 2.0], 0.0, 2, 0.5).expect("delay"),
            2.0
        );
        assert_eq!(
            backoff_next_delay(vec![10.0], 0.5, 0, 0.0).expect("delay"),
            5.0
        );
        assert!(backoff_next_delay(vec![], 0.5, 0, 0.5).is_err());
        assert_eq!(backoff_clamped_jitter(5.0), 0.99);
        assert_eq!(backoff_clamped_jitter(-1.0), 0.0);
    }

    #[test]
    fn preview_paths_and_entries_round_trip() {
        let root = std::env::temp_dir().join(format!(
            "mizar-ffi-preview-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or(0)
        ));
        let root_text = root.to_string_lossy().into_owned();
        let path = preview_file_path(&root_text, "h", "s", "docs/report.md");
        assert!(path.contains("report.md"));
        assert_eq!(
            preview_load_entry_json(&root_text, "h", "s", "docs/report.md"),
            "null"
        );
        let entry =
            r#"{"byteSize":3,"modifiedAt":1700000000000,"storedAt":800000000,"name":"report.md"}"#;
        preview_store_entry_json(&root_text, "h", "s", "docs/report.md", entry).expect("store");
        let loaded = preview_load_entry_json(&root_text, "h", "s", "docs/report.md");
        assert!(loaded.contains("report.md"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stash_files_round_trip() {
        let root = std::env::temp_dir().join(format!(
            "mizar-ffi-stash-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or(0)
        ));
        let root_text = root.to_string_lossy().into_owned();
        assert_eq!(stash_load_json(&root_text, "h", "s"), "[]");
        let path = stash_path(&root_text, "h", "s");
        assert!(path.ends_with("h/s.json"));
        assert!(stash_host_directory(&root_text, "h").ends_with("h"));
        let records = r#"[{"hostId":"h","sessionId":"s","turn":1,"epoch":2,"replay":{"state":1,"interval":2},"bundleId":"b","createdAt":3,"storedAt":800000000}]"#;
        stash_store_json(&root_text, "h", "s", records).expect("store");
        let loaded = stash_load_json(&root_text, "h", "s");
        assert!(loaded.contains("bundleId"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn text_and_path_rules_match_swift() {
        assert_eq!(sent_media_prompt_key("  hi \n"), "hi");
        assert!(sent_media_is_media_only("   "));
        assert!(!sent_media_is_media_only("x"));
        assert_eq!(sent_media_component("a/b"), "a_002Fb");
        assert_eq!(sent_media_component(""), "session");
        assert_eq!(sent_media_file_name("../x"), "x");
        assert_eq!(sent_media_file_name(".."), "file");
    }
}
