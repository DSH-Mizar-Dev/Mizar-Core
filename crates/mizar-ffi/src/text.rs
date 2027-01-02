//! Markdown, code highlighting, and unified-diff JSON bridge for `MizarKit`.
//!
//! The parsers live in `mizar-text`; the shell only turns the JSON back into
//! its own view models so SwiftUI keeps its existing shapes.

use std::collections::BTreeMap;

use mizar_protocol::JsonValue;
use mizar_text::{
    CodeSyntaxHighlighter, CodeSyntaxLanguage, CodeTokenKind, MarkdownBlock, MarkdownBlocks,
    MarkdownTableAlignment, UnifiedDiffKind, UnifiedDiffParser,
};

fn language_from_wire(raw: &str) -> Option<CodeSyntaxLanguage> {
    Some(match raw {
        "swift" => CodeSyntaxLanguage::Swift,
        "rust" => CodeSyntaxLanguage::Rust,
        "typescript" => CodeSyntaxLanguage::TypeScript,
        "javascript" => CodeSyntaxLanguage::JavaScript,
        "python" => CodeSyntaxLanguage::Python,
        "go" => CodeSyntaxLanguage::Go,
        "cFamily" => CodeSyntaxLanguage::CFamily,
        "java" => CodeSyntaxLanguage::Java,
        "kotlin" => CodeSyntaxLanguage::Kotlin,
        "json" => CodeSyntaxLanguage::Json,
        "yaml" => CodeSyntaxLanguage::Yaml,
        "toml" => CodeSyntaxLanguage::Toml,
        "shell" => CodeSyntaxLanguage::Shell,
        "sql" => CodeSyntaxLanguage::Sql,
        "html" => CodeSyntaxLanguage::Html,
        "css" => CodeSyntaxLanguage::Css,
        "markdown" => CodeSyntaxLanguage::Markdown,
        "diff" => CodeSyntaxLanguage::Diff,
        "dockerfile" => CodeSyntaxLanguage::Dockerfile,
        "makefile" => CodeSyntaxLanguage::Makefile,
        "plain" => CodeSyntaxLanguage::Plain,
        _ => return None,
    })
}

fn language_wire(language: CodeSyntaxLanguage) -> &'static str {
    match language {
        CodeSyntaxLanguage::Swift => "swift",
        CodeSyntaxLanguage::Rust => "rust",
        CodeSyntaxLanguage::TypeScript => "typescript",
        CodeSyntaxLanguage::JavaScript => "javascript",
        CodeSyntaxLanguage::Python => "python",
        CodeSyntaxLanguage::Go => "go",
        CodeSyntaxLanguage::CFamily => "cFamily",
        CodeSyntaxLanguage::Java => "java",
        CodeSyntaxLanguage::Kotlin => "kotlin",
        CodeSyntaxLanguage::Json => "json",
        CodeSyntaxLanguage::Yaml => "yaml",
        CodeSyntaxLanguage::Toml => "toml",
        CodeSyntaxLanguage::Shell => "shell",
        CodeSyntaxLanguage::Sql => "sql",
        CodeSyntaxLanguage::Html => "html",
        CodeSyntaxLanguage::Css => "css",
        CodeSyntaxLanguage::Markdown => "markdown",
        CodeSyntaxLanguage::Diff => "diff",
        CodeSyntaxLanguage::Dockerfile => "dockerfile",
        CodeSyntaxLanguage::Makefile => "makefile",
        CodeSyntaxLanguage::Plain => "plain",
    }
}

fn token_kind_wire(kind: CodeTokenKind) -> &'static str {
    match kind {
        CodeTokenKind::Keyword => "keyword",
        CodeTokenKind::Type => "type",
        CodeTokenKind::String => "string",
        CodeTokenKind::Comment => "comment",
        CodeTokenKind::Number => "number",
        CodeTokenKind::Attribute => "attribute",
        CodeTokenKind::Function => "function",
        CodeTokenKind::Property => "property",
        CodeTokenKind::Tag => "tag",
        CodeTokenKind::DiffAddition => "diffAddition",
        CodeTokenKind::DiffDeletion => "diffDeletion",
        CodeTokenKind::DiffHunk => "diffHunk",
    }
}

fn string_value(text: &str) -> JsonValue {
    JsonValue::String(text.to_string())
}

fn int_value(value: usize) -> JsonValue {
    JsonValue::Integer(value as i64)
}

fn opt_string_value(value: Option<&str>) -> JsonValue {
    match value {
        Some(text) => string_value(text),
        None => JsonValue::Null,
    }
}

/// Drawn name for one language wire code.
pub(crate) fn language_display_name(raw: &str) -> String {
    language_from_wire(raw)
        .map(|language| language.display_name().to_string())
        .unwrap_or_else(|| "Plain Text".to_string())
}

/// Language wire code from a file name or path.
pub(crate) fn language_detect_file_name(file_name: &str) -> String {
    language_wire(CodeSyntaxLanguage::detect_file_name(file_name)).to_string()
}

/// Language wire code from a Markdown fence info string.
pub(crate) fn language_detect_hint(language_hint: Option<&str>) -> String {
    language_wire(CodeSyntaxLanguage::detect_language_hint(language_hint)).to_string()
}

/// Highlighted spans as JSON `{kind, location, length}` with UTF-16 offsets.
pub(crate) fn tokenize_json(source: &str, language: &str, byte_limit: u64) -> String {
    let Some(language) = language_from_wire(language) else {
        return "[]".to_string();
    };
    let spans = CodeSyntaxHighlighter::tokenize_with_limit(
        source,
        language,
        usize::try_from(byte_limit).unwrap_or(usize::MAX),
    );
    let items = spans
        .iter()
        .map(|span| {
            let mut object = BTreeMap::new();
            object.insert("kind".into(), string_value(token_kind_wire(span.kind)));
            object.insert("location".into(), int_value(span.utf16_location));
            object.insert("length".into(), int_value(span.utf16_length));
            JsonValue::Object(object)
        })
        .collect();
    JsonValue::Array(items).to_json()
}

fn alignment_wire(alignment: MarkdownTableAlignment) -> &'static str {
    match alignment {
        MarkdownTableAlignment::Leading => "leading",
        MarkdownTableAlignment::Center => "center",
        MarkdownTableAlignment::Trailing => "trailing",
    }
}

fn block_to_value(block: &MarkdownBlock) -> JsonValue {
    let mut object = BTreeMap::new();
    match block {
        MarkdownBlock::Paragraph(text) => {
            object.insert("kind".into(), string_value("paragraph"));
            object.insert("text".into(), string_value(text));
        }
        MarkdownBlock::Heading { level, text } => {
            object.insert("kind".into(), string_value("heading"));
            object.insert("level".into(), JsonValue::Integer(i64::from(*level)));
            object.insert("text".into(), string_value(text));
        }
        MarkdownBlock::List(items) => {
            object.insert("kind".into(), string_value("list"));
            let items: Vec<JsonValue> = items
                .iter()
                .map(|item| {
                    let mut nested = BTreeMap::new();
                    nested.insert("marker".into(), string_value(&item.marker));
                    nested.insert("indent".into(), int_value(item.indent));
                    nested.insert("text".into(), string_value(&item.text));
                    JsonValue::Object(nested)
                })
                .collect();
            object.insert("items".into(), JsonValue::Array(items));
        }
        MarkdownBlock::Quote(text) => {
            object.insert("kind".into(), string_value("quote"));
            object.insert("text".into(), string_value(text));
        }
        MarkdownBlock::Code { language, text } => {
            object.insert("kind".into(), string_value("code"));
            object.insert("language".into(), opt_string_value(language.as_deref()));
            object.insert("text".into(), string_value(text));
        }
        MarkdownBlock::Table(table) => {
            object.insert("kind".into(), string_value("table"));
            let mut nested = BTreeMap::new();
            nested.insert(
                "header".into(),
                JsonValue::Array(table.header.iter().map(|cell| string_value(cell)).collect()),
            );
            nested.insert(
                "rows".into(),
                JsonValue::Array(
                    table
                        .rows
                        .iter()
                        .map(|row| {
                            JsonValue::Array(row.iter().map(|cell| string_value(cell)).collect())
                        })
                        .collect(),
                ),
            );
            nested.insert(
                "alignments".into(),
                JsonValue::Array(
                    table
                        .alignments
                        .iter()
                        .map(|alignment| string_value(alignment_wire(*alignment)))
                        .collect(),
                ),
            );
            object.insert("table".into(), JsonValue::Object(nested));
        }
        MarkdownBlock::Divider => {
            object.insert("kind".into(), string_value("divider"));
        }
        MarkdownBlock::Image { alt, path } => {
            object.insert("kind".into(), string_value("image"));
            object.insert("alt".into(), opt_string_value(alt.as_deref()));
            object.insert("path".into(), string_value(path));
        }
    }
    JsonValue::Object(object)
}

/// Parsed blocks as JSON.
pub(crate) fn markdown_parse_json(source: &str) -> String {
    let blocks = MarkdownBlocks::parse(source);
    JsonValue::Array(blocks.iter().map(block_to_value).collect()).to_json()
}

/// One image reference and its character length, or `null`.
pub(crate) fn markdown_image_reference_json(source: &str) -> String {
    let Some((reference, length)) = MarkdownBlocks::image_reference(source) else {
        return "null".to_string();
    };
    let mut object = BTreeMap::new();
    object.insert("alt".into(), opt_string_value(reference.alt.as_deref()));
    object.insert("destination".into(), string_value(&reference.destination));
    object.insert("length".into(), int_value(length));
    JsonValue::Object(object).to_json()
}

/// Every image reference a paragraph is made of, or `null`.
pub(crate) fn markdown_images_json(lines: &[String]) -> String {
    match MarkdownBlocks::images_in(lines) {
        Some(blocks) => JsonValue::Array(blocks.iter().map(block_to_value).collect()).to_json(),
        None => "null".to_string(),
    }
}

fn diff_kind_wire(kind: UnifiedDiffKind) -> &'static str {
    match kind {
        UnifiedDiffKind::FileHeader => "fileHeader",
        UnifiedDiffKind::HunkHeader => "hunkHeader",
        UnifiedDiffKind::Context => "context",
        UnifiedDiffKind::Addition => "addition",
        UnifiedDiffKind::Deletion => "deletion",
        UnifiedDiffKind::Meta => "meta",
    }
}

/// Unified diff rows as JSON.
pub(crate) fn unified_diff_parse_json(patch: &str) -> String {
    let lines = UnifiedDiffParser::parse(patch);
    let items = lines
        .iter()
        .map(|line| {
            let mut object = BTreeMap::new();
            object.insert("id".into(), int_value(line.id));
            object.insert("kind".into(), string_value(diff_kind_wire(line.kind)));
            object.insert("text".into(), string_value(&line.text));
            object.insert(
                "oldLine".into(),
                line.old_line
                    .map(JsonValue::Integer)
                    .unwrap_or(JsonValue::Null),
            );
            object.insert(
                "newLine".into(),
                line.new_line
                    .map(JsonValue::Integer)
                    .unwrap_or(JsonValue::Null),
            );
            JsonValue::Object(object)
        })
        .collect();
    JsonValue::Array(items).to_json()
}

/// File name and optional directory for one git path.
pub(crate) fn unified_diff_split_path(path: &str) -> (String, Option<String>) {
    let (file_name, directory) = UnifiedDiffParser::split_path(path);
    (file_name, directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlighter_bridge_uses_swift_wire_names() {
        let json = tokenize_json("let x = 1\n", "swift", 262_144);
        assert!(json.contains("\"kind\":\"keyword\""));
        assert_eq!(language_display_name("cFamily"), "C / C++");
        assert_eq!(language_detect_file_name("Foo.swift"), "swift");
        assert_eq!(language_detect_hint(Some("ts{1,3}")), "typescript");
        assert_eq!(language_detect_hint(None), "plain");
    }

    #[test]
    fn markdown_bridge_shapes_blocks() {
        let json = markdown_parse_json("# Title\n\n- a\n");
        assert!(json.contains("\"kind\":\"heading\""));
        assert!(json.contains("\"kind\":\"list\""));
        let image = markdown_image_reference_json("![a](b.png) tail");
        assert!(image.contains("\"destination\":\"b.png\""));
        assert_eq!(markdown_image_reference_json("plain"), "null");
        assert_eq!(markdown_images_json(&["text".into()]), "null");
    }

    #[test]
    fn diff_bridge_shapes_rows_and_paths() {
        let patch = "@@ -1,1 +1,1 @@\n-old\n+new\n";
        let json = unified_diff_parse_json(patch);
        assert!(json.contains("\"kind\":\"hunkHeader\""));
        assert!(json.contains("\"kind\":\"addition\""));
        assert_eq!(
            unified_diff_split_path("a/b/Foo.swift"),
            ("Foo.swift".to_string(), Some("a/b".to_string()))
        );
    }
}
