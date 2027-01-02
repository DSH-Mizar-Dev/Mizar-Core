//! Ports of the `UnifiedDiffParser` cases in `WorkspaceGitDetailTests.swift`.
//! Entitlement and SwiftUI layout tests are not part of this crate.

use std::collections::HashSet;

use mizar_text::{UnifiedDiffKind, UnifiedDiffParser};

fn multi_hunk_patch() -> String {
    let mut text = String::new();
    text.push_str("diff --git a/src/main.rs b/src/main.rs\n");
    text.push_str("index 1234567..89abcde 100644\n");
    text.push_str("--- a/src/main.rs\n");
    text.push_str("+++ b/src/main.rs\n");
    text.push_str("@@ -1,3 +1,4 @@ fn main() {\n");
    text.push_str(" fn main() {\n");
    text.push_str("-    old()\n");
    text.push_str("+    new()\n");
    text.push_str("+    added()\n");
    text.push_str(" }\n");
    text.push_str("@@ -10 +11,2 @@\n");
    text.push_str("-removed line\n");
    text.push_str("+first added\n");
    text.push_str("+second added\n");
    text.push_str("\\ No newline at end of file");
    text
}

#[test]
fn parser_tracks_old_and_new_line_numbers_across_hunks() {
    let lines = UnifiedDiffParser::parse(&multi_hunk_patch());
    assert!(!lines.iter().any(|line| line.text.contains("diff --git")));
    assert!(!lines.iter().any(|line| line.text.starts_with("index ")));
    assert!(!lines.iter().any(|line| line.text.starts_with("--- ")));
    assert!(!lines.iter().any(|line| line.text.starts_with("+++ ")));

    let hunk_headers: Vec<_> = lines
        .iter()
        .filter(|line| line.kind == UnifiedDiffKind::HunkHeader)
        .collect();
    assert_eq!(hunk_headers.len(), 2);
    assert!(hunk_headers[0].text.contains("@@ -1,3 +1,4 @@"));
    assert!(hunk_headers[0].text.contains("fn main()"));
    assert_eq!(hunk_headers[1].text, "@@ -10 +11,2 @@");

    let context: Vec<_> = lines
        .iter()
        .filter(|line| line.kind == UnifiedDiffKind::Context)
        .collect();
    assert_eq!(
        context
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        vec!["fn main() {", "}"]
    );
    assert_eq!(context[0].old_line, Some(1));
    assert_eq!(context[0].new_line, Some(1));
    assert_eq!(context[1].old_line, Some(3));
    assert_eq!(context[1].new_line, Some(4));

    let deletions: Vec<_> = lines
        .iter()
        .filter(|line| line.kind == UnifiedDiffKind::Deletion)
        .collect();
    assert_eq!(
        deletions
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        vec!["    old()", "removed line"]
    );
    assert_eq!(deletions[0].old_line, Some(2));
    assert_eq!(deletions[0].new_line, None);
    assert_eq!(deletions[1].old_line, Some(10));
    assert_eq!(deletions[1].new_line, None);

    let additions: Vec<_> = lines
        .iter()
        .filter(|line| line.kind == UnifiedDiffKind::Addition)
        .collect();
    assert_eq!(
        additions
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        vec!["    new()", "    added()", "first added", "second added"]
    );
    assert_eq!(
        additions
            .iter()
            .map(|line| line.new_line)
            .collect::<Vec<_>>(),
        vec![Some(2), Some(3), Some(11), Some(12)]
    );
    assert!(additions.iter().all(|line| line.old_line.is_none()));

    let meta: Vec<_> = lines
        .iter()
        .filter(|line| line.kind == UnifiedDiffKind::Meta)
        .collect();
    assert_eq!(meta.len(), 1);
    assert_eq!(meta[0].text, "\\ No newline at end of file");
    assert_eq!(meta[0].old_line, None);
    assert_eq!(meta[0].new_line, None);

    let identifiers: HashSet<_> = lines.iter().map(|line| line.id).collect();
    assert_eq!(identifiers.len(), lines.len());
}

#[test]
fn parser_handles_single_line_hunks_without_comma() {
    let patch = "@@ -1 +1,2 @@\n-old\n+new\n+more";
    let lines = UnifiedDiffParser::parse(patch);
    assert_eq!(
        lines.first().map(|line| line.kind),
        Some(UnifiedDiffKind::HunkHeader)
    );
    let addition = lines
        .iter()
        .find(|line| line.kind == UnifiedDiffKind::Addition);
    assert_eq!(addition.and_then(|line| line.new_line), Some(1));
    let deletion = lines
        .iter()
        .find(|line| line.kind == UnifiedDiffKind::Deletion);
    assert_eq!(deletion.and_then(|line| line.old_line), Some(1));
    let last_addition = lines
        .iter()
        .rev()
        .find(|line| line.kind == UnifiedDiffKind::Addition);
    assert_eq!(last_addition.and_then(|line| line.new_line), Some(2));
}

#[test]
fn split_path_separates_file_name_and_directory() {
    let nested = UnifiedDiffParser::split_path("a/b/Foo.swift");
    assert_eq!(nested.0, "Foo.swift");
    assert_eq!(nested.1.as_deref(), Some("a/b"));

    let root = UnifiedDiffParser::split_path("README.md");
    assert_eq!(root.0, "README.md");
    assert_eq!(root.1, None);

    let deep = UnifiedDiffParser::split_path("Sources/App/Views/Card.swift");
    assert_eq!(deep.0, "Card.swift");
    assert_eq!(deep.1.as_deref(), Some("Sources/App/Views"));
}
