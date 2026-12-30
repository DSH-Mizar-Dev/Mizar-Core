//! Single-pass source highlighter.
//!
//! Ported from iOS 1.0.4 `CodeSyntaxHighlighter.swift`. Offsets are UTF-16 code
//! units, the same unit `NSRange` uses. Plain text yields no spans.

mod lexer;
mod lexicon;

/// How many UTF-8 bytes of a file are coloured by [`CodeSyntaxHighlighter::tokenize`].
pub const DEFAULT_HIGHLIGHT_BYTE_LIMIT: usize = 262_144;

/// A language the highlighter knows how to colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeSyntaxLanguage {
    Swift,
    Rust,
    TypeScript,
    JavaScript,
    Python,
    Go,
    CFamily,
    Java,
    Kotlin,
    Json,
    Yaml,
    Toml,
    Shell,
    Sql,
    Html,
    Css,
    Markdown,
    Diff,
    Dockerfile,
    Makefile,
    Plain,
}

impl CodeSyntaxLanguage {
    /// Declaration order, matching Swift `CaseIterable`.
    pub const ALL: [Self; 21] = [
        Self::Swift,
        Self::Rust,
        Self::TypeScript,
        Self::JavaScript,
        Self::Python,
        Self::Go,
        Self::CFamily,
        Self::Java,
        Self::Kotlin,
        Self::Json,
        Self::Yaml,
        Self::Toml,
        Self::Shell,
        Self::Sql,
        Self::Html,
        Self::Css,
        Self::Markdown,
        Self::Diff,
        Self::Dockerfile,
        Self::Makefile,
        Self::Plain,
    ];

    /// The name drawn in the preview subtitle and on a code block.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Swift => "Swift",
            Self::Rust => "Rust",
            Self::TypeScript => "TypeScript",
            Self::JavaScript => "JavaScript",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::CFamily => "C / C++",
            Self::Java => "Java",
            Self::Kotlin => "Kotlin",
            Self::Json => "JSON",
            Self::Yaml => "YAML",
            Self::Toml => "TOML",
            Self::Shell => "Shell",
            Self::Sql => "SQL",
            Self::Html => "HTML / XML",
            Self::Css => "CSS",
            Self::Markdown => "Markdown",
            Self::Diff => "Diff",
            Self::Dockerfile => "Dockerfile",
            Self::Makefile => "Makefile",
            Self::Plain => "Plain Text",
        }
    }

    /// The language of a file name or path. Only the last component is read.
    pub fn detect_file_name(file_name: &str) -> Self {
        let base = last_path_component(file_name);
        let lower = base.to_lowercase();
        match lower.as_str() {
            "dockerfile" | "containerfile" => return Self::Dockerfile,
            "makefile" | "gnumakefile" => return Self::Makefile,
            "cargo.lock" => return Self::Toml,
            ".zshrc" | ".bashrc" | ".bash_profile" | ".zprofile" | ".profile" | ".zlogin"
            | ".bash_login" => return Self::Shell,
            "podfile" | "fastfile" | "gemfile" => return Self::Plain,
            ".gitignore" | ".gitattributes" | ".gitmodules" => return Self::Plain,
            _ => {}
        }
        if lower.starts_with("dockerfile") {
            return Self::Dockerfile;
        }
        by_extension(path_extension(&lower)).unwrap_or(Self::Plain)
    }

    /// The language of a Markdown fence info string.
    ///
    /// The first token is the language. A brace suffix (`ts{1,3}`) and
    /// surrounding whitespace are ignored. An unknown hint is plain.
    pub fn detect_language_hint(language_hint: Option<&str>) -> Self {
        let Some(language_hint) = language_hint else {
            return Self::Plain;
        };
        let trimmed = language_hint.trim_matches(is_swift_whitespace);
        if trimmed.is_empty() {
            return Self::Plain;
        }
        let head = trimmed
            .split([' ', '\t', ','])
            .find(|part| !part.is_empty())
            .unwrap_or(trimmed);
        let mut key = head.to_lowercase();
        if let Some(brace) = key.find('{') {
            key.truncate(brace);
        }
        let key = key.trim_matches(|c| c == ':' || c == ';');
        by_hint(key).unwrap_or(Self::Plain)
    }
}

/// What a coloured span is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeTokenKind {
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Attribute,
    Function,
    Property,
    Tag,
    DiffAddition,
    DiffDeletion,
    DiffHunk,
}

/// One coloured range, in UTF-16 code units from the start of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodeTokenSpan {
    pub kind: CodeTokenKind,
    pub utf16_location: usize,
    pub utf16_length: usize,
}

/// A hand-written scanner. No regular expressions.
pub struct CodeSyntaxHighlighter;

impl CodeSyntaxHighlighter {
    pub const DEFAULT_HIGHLIGHT_BYTE_LIMIT: usize = DEFAULT_HIGHLIGHT_BYTE_LIMIT;

    /// Colour `source` as `language`, using the default byte budget.
    pub fn tokenize(source: &str, language: CodeSyntaxLanguage) -> Vec<CodeTokenSpan> {
        Self::tokenize_with_limit(source, language, DEFAULT_HIGHLIGHT_BYTE_LIMIT)
    }

    /// Colour `source` as `language`.
    ///
    /// `byte_limit` is a UTF-8 budget. Zero colours nothing. Past the budget,
    /// colouring stops on the last newline inside it.
    pub fn tokenize_with_limit(
        source: &str,
        language: CodeSyntaxLanguage,
        byte_limit: usize,
    ) -> Vec<CodeTokenSpan> {
        if language == CodeSyntaxLanguage::Plain || byte_limit == 0 || source.is_empty() {
            return Vec::new();
        }
        let prefix = highlight_prefix(source, byte_limit);
        if prefix.is_empty() {
            return Vec::new();
        }
        lexer::Lexer::tokenize(prefix, language)
    }
}

/// Longest prefix that ends on a newline inside `byte_limit` UTF-8 bytes.
///
/// Swift walks extended grapheme clusters. This walks Unicode scalars, which
/// is the same for the scalars in source files and in the 1.0.4 tests. A file
/// with no newline inside the budget is cut on a scalar boundary.
fn highlight_prefix(source: &str, byte_limit: usize) -> &str {
    let mut bytes = 0usize;
    let mut end = 0usize;
    let mut last_newline_end = None;
    for (idx, ch) in source.char_indices() {
        let extra = ch.len_utf8();
        if bytes + extra > byte_limit {
            break;
        }
        bytes += extra;
        end = idx + extra;
        if ch == '\n' {
            last_newline_end = Some(end);
        }
    }
    if end == source.len() {
        return source;
    }
    if let Some(newline) = last_newline_end {
        if newline > 0 {
            return &source[..newline];
        }
    }
    &source[..end]
}

fn last_path_component(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { "" } else { "/" };
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn path_extension(base: &str) -> &str {
    if let Some(rest) = base.strip_prefix('.') {
        if !rest.contains('.') {
            return "";
        }
    }
    match base.rfind('.') {
        Some(index) if index + 1 < base.len() => &base[index + 1..],
        _ => "",
    }
}

fn is_swift_whitespace(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t'
            | '\n'
            | '\r'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

fn by_extension(ext: &str) -> Option<CodeSyntaxLanguage> {
    Some(match ext {
        "swift" => CodeSyntaxLanguage::Swift,
        "rs" => CodeSyntaxLanguage::Rust,
        "ts" | "tsx" | "mts" | "cts" => CodeSyntaxLanguage::TypeScript,
        "js" | "jsx" | "mjs" | "cjs" => CodeSyntaxLanguage::JavaScript,
        "py" | "pyi" => CodeSyntaxLanguage::Python,
        "go" => CodeSyntaxLanguage::Go,
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" | "m" | "mm" => CodeSyntaxLanguage::CFamily,
        "java" => CodeSyntaxLanguage::Java,
        "kt" | "kts" => CodeSyntaxLanguage::Kotlin,
        "json" | "jsonc" => CodeSyntaxLanguage::Json,
        "yml" | "yaml" => CodeSyntaxLanguage::Yaml,
        "toml" => CodeSyntaxLanguage::Toml,
        "sh" | "bash" | "zsh" => CodeSyntaxLanguage::Shell,
        "sql" => CodeSyntaxLanguage::Sql,
        "html" | "htm" | "xml" | "svg" | "plist" => CodeSyntaxLanguage::Html,
        "css" | "scss" | "less" => CodeSyntaxLanguage::Css,
        "md" | "markdown" => CodeSyntaxLanguage::Markdown,
        "diff" | "patch" => CodeSyntaxLanguage::Diff,
        "dockerfile" => CodeSyntaxLanguage::Dockerfile,
        "makefile" | "mk" => CodeSyntaxLanguage::Makefile,
        _ => return None,
    })
}

fn by_hint(key: &str) -> Option<CodeSyntaxLanguage> {
    Some(match key {
        "swift" => CodeSyntaxLanguage::Swift,
        "rs" | "rust" => CodeSyntaxLanguage::Rust,
        "ts" | "tsx" | "typescript" | "mts" | "cts" => CodeSyntaxLanguage::TypeScript,
        "js" | "jsx" | "javascript" | "mjs" | "cjs" | "node" => CodeSyntaxLanguage::JavaScript,
        "py" | "python" | "pyi" => CodeSyntaxLanguage::Python,
        "go" | "golang" => CodeSyntaxLanguage::Go,
        "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "m" | "mm" | "objc"
        | "objective-c" | "objectivec" | "obj-c" => CodeSyntaxLanguage::CFamily,
        "java" => CodeSyntaxLanguage::Java,
        "kt" | "kts" | "kotlin" => CodeSyntaxLanguage::Kotlin,
        "json" | "jsonc" => CodeSyntaxLanguage::Json,
        "yml" | "yaml" => CodeSyntaxLanguage::Yaml,
        "toml" => CodeSyntaxLanguage::Toml,
        "sh" | "bash" | "zsh" | "shell" | "shellscript" => CodeSyntaxLanguage::Shell,
        "sql" => CodeSyntaxLanguage::Sql,
        "html" | "htm" | "xml" | "svg" | "plist" => CodeSyntaxLanguage::Html,
        "css" | "scss" | "less" => CodeSyntaxLanguage::Css,
        "md" | "markdown" => CodeSyntaxLanguage::Markdown,
        "diff" | "patch" => CodeSyntaxLanguage::Diff,
        "dockerfile" | "docker" => CodeSyntaxLanguage::Dockerfile,
        "makefile" | "make" => CodeSyntaxLanguage::Makefile,
        "text" | "txt" | "plain" => CodeSyntaxLanguage::Plain,
        _ => return None,
    })
}
