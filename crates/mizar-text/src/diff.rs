//! Unified diff rows for the git detail sheet.
//!
//! Ported from the `UnifiedDiffParser` enum in iOS 1.0.4
//! `SessionWorkspaceGitCard.swift`. SwiftUI views are not part of this crate.

/// One renderable row of a unified patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedDiffLine {
    pub id: usize,
    pub kind: UnifiedDiffKind,
    pub text: String,
    pub old_line: Option<i64>,
    pub new_line: Option<i64>,
}

/// What a parsed diff row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnifiedDiffKind {
    FileHeader,
    HunkHeader,
    Context,
    Addition,
    Deletion,
    Meta,
}

/// Namespace matching the Swift `UnifiedDiffParser` enum.
pub struct UnifiedDiffParser;

impl UnifiedDiffParser {
    /// Parse a patch into display rows.
    ///
    /// Noisy git headers are dropped. Hunk headers keep their function context,
    /// and line numbers come from each `@@ -a,b +c,d @@` range.
    pub fn parse(patch: &str) -> Vec<UnifiedDiffLine> {
        let mut result = Vec::new();
        let mut old_line = 0i64;
        let mut new_line = 0i64;
        let mut in_hunk = false;
        let mut next_id = 0usize;

        for raw in patch.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.is_empty() {
                continue;
            }

            if line.starts_with("@@") {
                if let Some((old_start, new_start)) = parse_hunk_range(line) {
                    old_line = old_start;
                    new_line = new_start;
                    in_hunk = true;
                    push(
                        &mut result,
                        &mut next_id,
                        UnifiedDiffKind::HunkHeader,
                        trim_ws(line),
                        None,
                        None,
                    );
                }
                continue;
            }

            if line.starts_with('\\') {
                push(
                    &mut result,
                    &mut next_id,
                    UnifiedDiffKind::Meta,
                    trim_ws(line),
                    None,
                    None,
                );
                continue;
            }

            if is_noisy_git_header(line) {
                continue;
            }

            if line.starts_with("Binary files ") || line.starts_with("Only in ") {
                push(
                    &mut result,
                    &mut next_id,
                    UnifiedDiffKind::FileHeader,
                    line.to_string(),
                    None,
                    None,
                );
                continue;
            }

            if !in_hunk {
                continue;
            }

            if let Some(text) = line.strip_prefix('+') {
                push(
                    &mut result,
                    &mut next_id,
                    UnifiedDiffKind::Addition,
                    text.to_string(),
                    None,
                    Some(new_line),
                );
                new_line += 1;
            } else if let Some(text) = line.strip_prefix('-') {
                push(
                    &mut result,
                    &mut next_id,
                    UnifiedDiffKind::Deletion,
                    text.to_string(),
                    Some(old_line),
                    None,
                );
                old_line += 1;
            } else if let Some(text) = line.strip_prefix(' ') {
                push(
                    &mut result,
                    &mut next_id,
                    UnifiedDiffKind::Context,
                    text.to_string(),
                    Some(old_line),
                    Some(new_line),
                );
                old_line += 1;
                new_line += 1;
            } else {
                push(
                    &mut result,
                    &mut next_id,
                    UnifiedDiffKind::Meta,
                    line.to_string(),
                    None,
                    None,
                );
            }
        }

        result
    }

    /// Split a repository path into its file name and optional directory.
    ///
    /// `a/b/Foo.swift` becomes `("Foo.swift", Some("a/b"))`. A path with no
    /// slash returns `(path, None)`.
    pub fn split_path(path: &str) -> (String, Option<String>) {
        let trimmed = trim_ws_and_newlines(path);
        let Some(slash) = trimmed.rfind('/') else {
            return (trimmed, None);
        };
        let file = &trimmed[slash + 1..];
        let mut directory = trimmed[..slash].to_string();
        while directory.ends_with('/') {
            directory.pop();
        }
        let file_name = if file.is_empty() {
            trimmed
        } else {
            file.to_string()
        };
        let directory = if directory.is_empty() {
            None
        } else {
            Some(directory)
        };
        (file_name, directory)
    }
}

fn push(
    result: &mut Vec<UnifiedDiffLine>,
    next_id: &mut usize,
    kind: UnifiedDiffKind,
    text: String,
    old_line: Option<i64>,
    new_line: Option<i64>,
) {
    result.push(UnifiedDiffLine {
        id: *next_id,
        kind,
        text,
        old_line,
        new_line,
    });
    *next_id += 1;
}

fn is_noisy_git_header(line: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "diff --git ",
        "index ",
        "--- ",
        "+++ ",
        "new file mode ",
        "deleted file mode ",
        "old mode ",
        "new mode ",
        "similarity index ",
        "rename from ",
        "rename to ",
        "copy from ",
        "copy to ",
    ];
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

fn parse_hunk_range(line: &str) -> Option<(i64, i64)> {
    let start = line.find("@@")?;
    let after = start + 2;
    let end_rel = line[after..].find("@@")?;
    let inner = trim_ws(&line[after..after + end_rel]);
    let mut tokens = inner.split(' ').filter(|token| !token.is_empty());
    let old = tokens.next()?;
    let new = tokens.next()?;
    let old_start = parse_range_start(old, '-')?;
    let new_start = parse_range_start(new, '+')?;
    Some((old_start, new_start))
}

fn parse_range_start(token: &str, prefix: char) -> Option<i64> {
    let mut chars = token.chars();
    if chars.next() != Some(prefix) {
        return None;
    }
    let body: String = chars.collect();
    let first = body.split(',').next().unwrap_or("");
    if first.is_empty() {
        return None;
    }
    first.parse().ok()
}

fn is_line_whitespace(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

fn is_whitespace_or_newline(c: char) -> bool {
    is_line_whitespace(c)
        || matches!(
            c,
            '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
        )
}

fn trim_ws(s: &str) -> String {
    s.trim_matches(is_line_whitespace).to_string()
}

fn trim_ws_and_newlines(s: &str) -> String {
    s.trim_matches(is_whitespace_or_newline).to_string()
}
