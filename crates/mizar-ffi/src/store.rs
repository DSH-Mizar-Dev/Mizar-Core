//! JSON bridge for the 1.0.4 on-disk stores.
//!
//! The shell still owns asset bytes and image decoding. Index encoding,
//! bundle matching, LRU ordering, and path components run here so iOS and
//! Android agree on one implementation.

use std::path::Path;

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
