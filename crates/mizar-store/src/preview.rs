//! Preview bytes and their `*.meta.json` sidecar.
//!
//! The bytes themselves are the file the phone already read; this module records
//! the path and the `PreviewCacheEntry` JSON. `index.json` in the same folder is
//! the preview history store, which is a different type and is not written here.

use std::path::{Path, PathBuf};

use mizar_protocol::JsonValue;

use crate::date::SwiftDate;
use crate::error::StoreError;
use crate::io::{atomic_write, read_optional};
use crate::jsonext::{
    expect_object, json_i64, json_str, number_value, parse_root, render, req_date, req_f64,
    req_i64, req_str, ObjectBuilder,
};
use crate::paths::{last_path_component, sanitize_preview};
use crate::sha256::{hex_encode, sha256};

/// Application Support folder name.
pub const PREVIEW_DIRECTORY: &str = "MizarPreviews";

/// Default byte cap before the oldest files are dropped.
pub const PREVIEW_BYTE_LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewCacheKey {
    pub host_id: String,
    pub session_id: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewCacheEntry {
    pub byte_size: i64,
    pub modified_at: f64,
    pub stored_at: SwiftDate,
    pub name: String,
}

impl PreviewCacheEntry {
    pub fn to_json(&self) -> Result<String, StoreError> {
        render(encode_entry(self))
    }

    pub fn from_json(text: &str) -> Result<Self, StoreError> {
        decode_entry(&parse_root(text)?)
    }
}

/// `{dir}/{host}/{session}/{sha256(path)[0..16]}-{sanitized file name}`.
pub fn preview_file_path(directory: &Path, key: &PreviewCacheKey) -> PathBuf {
    let digest = sha256(key.path.as_bytes());
    let stamp = hex_encode(&digest[..8]);
    let name = sanitize_preview(last_path_component(&key.path));
    directory
        .join(sanitize_preview(&key.host_id))
        .join(sanitize_preview(&key.session_id))
        .join(format!("{stamp}-{name}"))
}

/// `URL.appendingPathExtension("meta.json")`: `report.md` becomes `report.md.meta.json`.
pub fn preview_meta_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_os_string();
    name.push(".meta.json");
    PathBuf::from(name)
}

pub fn load_preview_entry(
    directory: &Path,
    key: &PreviewCacheKey,
) -> Result<Option<PreviewCacheEntry>, StoreError> {
    let path = preview_meta_path(&preview_file_path(directory, key));
    match read_optional(&path)? {
        None => Ok(None),
        Some(text) => Ok(Some(PreviewCacheEntry::from_json(&text)?)),
    }
}

/// Write the sidecar only. The cached file bytes are not touched.
pub fn store_preview_entry(
    directory: &Path,
    key: &PreviewCacheKey,
    entry: &PreviewCacheEntry,
) -> Result<(), StoreError> {
    let path = preview_meta_path(&preview_file_path(directory, key));
    let json = entry.to_json()?;
    atomic_write(&path, json.as_bytes())
}

fn decode_entry(value: &mizar_protocol::JsonValue) -> Result<PreviewCacheEntry, StoreError> {
    let map = expect_object(value, "meta")?;
    Ok(PreviewCacheEntry {
        byte_size: req_i64(map, "byteSize")?,
        modified_at: req_f64(map, "modifiedAt")?,
        stored_at: req_date(map, "storedAt")?,
        name: req_str(map, "name")?,
    })
}

fn encode_entry(entry: &PreviewCacheEntry) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("byteSize", json_i64(entry.byte_size));
    object.field("modifiedAt", number_value(entry.modified_at, "modifiedAt")?);
    object.field("storedAt", entry.stored_at.to_json("storedAt")?);
    object.field("name", json_str(&entry.name));
    Ok(object.finish())
}
