//! `MizarSentMedia/index.json`: a JSON array of `SentMediaBundle`.
//!
//! The app writes this file with `JSONEncoder.outputFormatting = [.sortedKeys]`.
//! Object keys here are sorted because `JsonValue` objects are a `BTreeMap`.
//! Asset bytes, thumbnails, and LRU deletion are not performed: eviction is only
//! the choice of which bundle is oldest.

use std::path::{Path, PathBuf};

use mizar_protocol::JsonValue;

use crate::date::SwiftDate;
use crate::error::StoreError;
use crate::io::{atomic_write, read_optional};
use crate::jsonext::{
    decode_array, expect_object, json_bool, json_i64, json_str, number_value, opt_f64, opt_str,
    parse_root, render, req_bool, req_date, req_i64, req_str, ObjectBuilder,
};
use crate::paths::{safe_file_name, sent_media_component};

/// Application Support folder name.
pub const SENT_MEDIA_DIRECTORY: &str = "MizarSentMedia";

/// The index file inside that folder.
pub const SENT_MEDIA_INDEX: &str = "index.json";

/// Default LRU cap from `SentMediaStore`, in bytes of asset files, not the index.
pub const SENT_MEDIA_MAX_BYTES: u64 = 150 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct SentMediaItem {
    /// Canonical UUID text, case preserved.
    pub id: String,
    pub is_image: bool,
    pub name: String,
    pub media_type: String,
    pub byte_size: i64,
    pub pixel_width: Option<f64>,
    pub pixel_height: Option<f64>,
    pub display_file_name: Option<String>,
    pub thumbnail_file_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SentMediaBundle {
    pub id: String,
    pub session_id: String,
    pub prompt_key: String,
    pub is_media_only_placeholder: bool,
    pub created_at: SwiftDate,
    pub items: Vec<SentMediaItem>,
}

/// Trimmed prompt key, the same `whitespacesAndNewlines` trim Swift applies.
pub fn prompt_key(text: &str) -> String {
    text.trim().to_string()
}

/// True when the operator typed no words. Swift trims `rawUserText` first.
pub fn is_media_only_placeholder(raw_user_text: &str) -> bool {
    raw_user_text.trim().is_empty()
}

/// Bundles for one session and prompt, oldest first, in index order.
///
/// An empty `session_id` matches nothing. The query is trimmed; the stored
/// `promptKey` is compared as written.
pub fn bundles_matching<'a>(
    bundles: &'a [SentMediaBundle],
    text: &str,
    session_id: &str,
) -> Vec<&'a SentMediaBundle> {
    if session_id.is_empty() {
        return Vec::new();
    }
    let key = text.trim();
    bundles
        .iter()
        .filter(|bundle| bundle.session_id == session_id && bundle.prompt_key == key)
        .collect()
}

/// `occurrence_from_end == 0` is the newest match. Negative or past-the-end is `None`.
pub fn bundle_matching<'a>(
    bundles: &'a [SentMediaBundle],
    text: &str,
    session_id: &str,
    occurrence_from_end: i64,
) -> Option<&'a SentMediaBundle> {
    if occurrence_from_end < 0 {
        return None;
    }
    let matches = bundles_matching(bundles, text, session_id);
    let index = usize::try_from(occurrence_from_end).ok()?;
    if index >= matches.len() {
        return None;
    }
    Some(matches[matches.len() - 1 - index])
}

/// Index of the bundle Swift's LRU removes first. Ties keep the earlier index.
///
/// This does not delete files.
pub fn oldest_bundle_index(bundles: &[SentMediaBundle]) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (index, bundle) in bundles.iter().enumerate() {
        let created = bundle.created_at.reference_seconds;
        match best {
            None => best = Some((index, created)),
            Some((_, previous)) if created < previous => best = Some((index, created)),
            Some(_) => {}
        }
    }
    best.map(|(index, _)| index)
}

pub fn sent_media_index_path(root: &Path) -> PathBuf {
    root.join(SENT_MEDIA_INDEX)
}

pub fn sent_media_session_directory(root: &Path, session_id: &str) -> PathBuf {
    root.join(sent_media_component(session_id))
}

/// Asset path. The file name is the last path piece, and `.` / `..` stay inside the session directory.
pub fn sent_media_file_path(root: &Path, session_id: &str, file_name: &str) -> PathBuf {
    sent_media_session_directory(root, session_id).join(safe_file_name(file_name))
}

/// Safe session directory component for the sent-media store.
pub fn sent_media_component_name(session_id: &str) -> String {
    sent_media_component(session_id)
}

/// Last path piece for an asset file name; `.` and `..` become `file`.
pub fn sent_media_file_name(file_name: &str) -> String {
    safe_file_name(file_name)
}

/// One bundle as its index JSON object.
pub fn encode_sent_media_bundle(bundle: &SentMediaBundle) -> Result<String, StoreError> {
    Ok(encode_bundle(bundle)?.to_json())
}

/// Decode one bundle object from its index JSON.
pub fn decode_sent_media_bundle(text: &str) -> Result<SentMediaBundle, StoreError> {
    let root = parse_root(text)?;
    decode_bundle(&root)
}

pub fn encode_sent_media_index(bundles: &[SentMediaBundle]) -> Result<String, StoreError> {
    let mut items = Vec::with_capacity(bundles.len());
    for bundle in bundles {
        items.push(encode_bundle(bundle)?);
    }
    render(Ok(JsonValue::Array(items)))
}

pub fn decode_sent_media_index(text: &str) -> Result<Vec<SentMediaBundle>, StoreError> {
    match parse_root(text)? {
        JsonValue::Array(items) => decode_array(&items, decode_bundle),
        _ => Err(StoreError::Field("index")),
    }
}

/// Missing index is an empty list, as on a first launch. Corrupt JSON is an error.
pub fn load_sent_media_index(root: &Path) -> Result<Vec<SentMediaBundle>, StoreError> {
    match read_optional(&sent_media_index_path(root))? {
        None => Ok(Vec::new()),
        Some(text) => decode_sent_media_index(&text),
    }
}

pub fn store_sent_media_index(root: &Path, bundles: &[SentMediaBundle]) -> Result<(), StoreError> {
    let json = encode_sent_media_index(bundles)?;
    atomic_write(&sent_media_index_path(root), json.as_bytes())
}

fn decode_bundle(value: &JsonValue) -> Result<SentMediaBundle, StoreError> {
    let map = expect_object(value, "index")?;
    Ok(SentMediaBundle {
        id: req_uuid(map, "id")?,
        session_id: req_str(map, "sessionId")?,
        prompt_key: req_str(map, "promptKey")?,
        is_media_only_placeholder: req_bool(map, "isMediaOnlyPlaceholder")?,
        created_at: req_date(map, "createdAt")?,
        items: decode_array(crate::jsonext::req_array(map, "items")?, decode_item)?,
    })
}

fn decode_item(value: &JsonValue) -> Result<SentMediaItem, StoreError> {
    let map = expect_object(value, "items")?;
    Ok(SentMediaItem {
        id: req_uuid(map, "id")?,
        is_image: req_bool(map, "isImage")?,
        name: req_str(map, "name")?,
        media_type: req_str(map, "mediaType")?,
        byte_size: req_i64(map, "byteSize")?,
        pixel_width: opt_f64(map, "pixelWidth")?,
        pixel_height: opt_f64(map, "pixelHeight")?,
        display_file_name: opt_str(map, "displayFileName")?,
        thumbnail_file_name: opt_str(map, "thumbnailFileName")?,
    })
}

fn encode_bundle(bundle: &SentMediaBundle) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("id", json_str(&bundle.id));
    object.field("sessionId", json_str(&bundle.session_id));
    object.field("promptKey", json_str(&bundle.prompt_key));
    object.field(
        "isMediaOnlyPlaceholder",
        json_bool(bundle.is_media_only_placeholder),
    );
    object.field("createdAt", bundle.created_at.to_json("createdAt")?);
    let mut items = Vec::with_capacity(bundle.items.len());
    for item in &bundle.items {
        items.push(encode_item(item)?);
    }
    object.field("items", JsonValue::Array(items));
    Ok(object.finish())
}

fn encode_item(item: &SentMediaItem) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("id", json_str(&item.id));
    object.field("isImage", json_bool(item.is_image));
    object.field("name", json_str(&item.name));
    object.field("mediaType", json_str(&item.media_type));
    object.field("byteSize", json_i64(item.byte_size));
    if let Some(width) = item.pixel_width {
        object.field("pixelWidth", number_value(width, "pixelWidth")?);
    }
    if let Some(height) = item.pixel_height {
        object.field("pixelHeight", number_value(height, "pixelHeight")?);
    }
    object.optional(
        "displayFileName",
        item.display_file_name.as_deref().map(json_str),
    );
    object.optional(
        "thumbnailFileName",
        item.thumbnail_file_name.as_deref().map(json_str),
    );
    Ok(object.finish())
}

fn req_uuid(
    map: &std::collections::BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<String, StoreError> {
    let value = req_str(map, key)?;
    if is_uuid(&value) {
        Ok(value)
    } else {
        Err(StoreError::Invalid(key))
    }
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    let groups = [8usize, 4, 4, 4, 12];
    let mut index = 0;
    for (group, length) in groups.iter().enumerate() {
        if group > 0 {
            if bytes[index] != b'-' {
                return false;
            }
            index += 1;
        }
        for _ in 0..*length {
            if !bytes[index].is_ascii_hexdigit() {
                return false;
            }
            index += 1;
        }
    }
    index == 36
}
