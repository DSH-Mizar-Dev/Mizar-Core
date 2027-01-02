//! Ports of `MizarKitTests/CodeSyntaxHighlighterTests.swift`.
//! Colour themes stay in the shell; these tests lock token kinds and ranges.

use std::collections::HashMap;

use mizar_text::{CodeSyntaxHighlighter, CodeSyntaxLanguage, CodeTokenKind, CodeTokenSpan};

fn token_text(source: &str, token: &CodeTokenSpan) -> String {
    let units: Vec<u16> = source.encode_utf16().collect();
    let start = token.utf16_location;
    let end = start + token.utf16_length;
    String::from_utf16(&units[start..end]).expect("token is valid utf-16")
}

fn spans(source: &str, language: CodeSyntaxLanguage) -> HashMap<String, CodeTokenKind> {
    let mut result = HashMap::new();
    for token in CodeSyntaxHighlighter::tokenize(source, language) {
        result.insert(token_text(source, &token), token.kind);
    }
    result
}

fn assert_valid(source: &str, language: CodeSyntaxLanguage) {
    let units: Vec<u16> = source.encode_utf16().collect();
    let mut cursor = 0usize;
    for token in CodeSyntaxHighlighter::tokenize(source, language) {
        assert!(token.utf16_location >= cursor);
        assert!(token.utf16_length > 0);
        assert!(token.utf16_location + token.utf16_length <= units.len());
        let _ = token_text(source, &token);
        cursor = token.utf16_location + token.utf16_length;
    }
}

#[test]
fn display_names() {
    assert_eq!(CodeSyntaxLanguage::Swift.display_name(), "Swift");
    assert_eq!(CodeSyntaxLanguage::Rust.display_name(), "Rust");
    assert_eq!(CodeSyntaxLanguage::TypeScript.display_name(), "TypeScript");
    assert_eq!(CodeSyntaxLanguage::JavaScript.display_name(), "JavaScript");
    assert_eq!(CodeSyntaxLanguage::Python.display_name(), "Python");
    assert_eq!(CodeSyntaxLanguage::Go.display_name(), "Go");
    assert_eq!(CodeSyntaxLanguage::CFamily.display_name(), "C / C++");
    assert_eq!(CodeSyntaxLanguage::Java.display_name(), "Java");
    assert_eq!(CodeSyntaxLanguage::Kotlin.display_name(), "Kotlin");
    assert_eq!(CodeSyntaxLanguage::Json.display_name(), "JSON");
    assert_eq!(CodeSyntaxLanguage::Yaml.display_name(), "YAML");
    assert_eq!(CodeSyntaxLanguage::Toml.display_name(), "TOML");
    assert_eq!(CodeSyntaxLanguage::Shell.display_name(), "Shell");
    assert_eq!(CodeSyntaxLanguage::Sql.display_name(), "SQL");
    assert_eq!(CodeSyntaxLanguage::Html.display_name(), "HTML / XML");
    assert_eq!(CodeSyntaxLanguage::Css.display_name(), "CSS");
    assert_eq!(CodeSyntaxLanguage::Markdown.display_name(), "Markdown");
    assert_eq!(CodeSyntaxLanguage::Diff.display_name(), "Diff");
    assert_eq!(CodeSyntaxLanguage::Dockerfile.display_name(), "Dockerfile");
    assert_eq!(CodeSyntaxLanguage::Makefile.display_name(), "Makefile");
    assert_eq!(CodeSyntaxLanguage::Plain.display_name(), "Plain Text");
    assert_eq!(CodeSyntaxLanguage::ALL.len(), 21);
}

#[test]
fn detect_file_name() {
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("App.swift"),
        CodeSyntaxLanguage::Swift
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Sources/lib.rs"),
        CodeSyntaxLanguage::Rust
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("view.tsx"),
        CodeSyntaxLanguage::TypeScript
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("app.mjs"),
        CodeSyntaxLanguage::JavaScript
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("main.py"),
        CodeSyntaxLanguage::Python
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("main.go"),
        CodeSyntaxLanguage::Go
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Widget.mm"),
        CodeSyntaxLanguage::CFamily
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Main.java"),
        CodeSyntaxLanguage::Java
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("App.kts"),
        CodeSyntaxLanguage::Kotlin
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("config.JSONC"),
        CodeSyntaxLanguage::Json
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("config.yml"),
        CodeSyntaxLanguage::Yaml
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Cargo.toml"),
        CodeSyntaxLanguage::Toml
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("script.zsh"),
        CodeSyntaxLanguage::Shell
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("query.sql"),
        CodeSyntaxLanguage::Sql
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("page.svg"),
        CodeSyntaxLanguage::Html
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("theme.scss"),
        CodeSyntaxLanguage::Css
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("README.md"),
        CodeSyntaxLanguage::Markdown
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("changes.patch"),
        CodeSyntaxLanguage::Diff
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Dockerfile"),
        CodeSyntaxLanguage::Dockerfile
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("dockerfile.dev"),
        CodeSyntaxLanguage::Dockerfile
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Makefile"),
        CodeSyntaxLanguage::Makefile
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("GNUmakefile"),
        CodeSyntaxLanguage::Makefile
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Cargo.lock"),
        CodeSyntaxLanguage::Toml
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name(".zshrc"),
        CodeSyntaxLanguage::Shell
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name(".bashrc"),
        CodeSyntaxLanguage::Shell
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name(".gitignore"),
        CodeSyntaxLanguage::Plain
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Podfile"),
        CodeSyntaxLanguage::Plain
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Fastfile"),
        CodeSyntaxLanguage::Plain
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("Gemfile"),
        CodeSyntaxLanguage::Plain
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_file_name("notes.txt"),
        CodeSyntaxLanguage::Plain
    );
}

#[test]
fn detect_hint() {
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(None),
        CodeSyntaxLanguage::Plain
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("  ")),
        CodeSyntaxLanguage::Plain
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("Swift")),
        CodeSyntaxLanguage::Swift
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("rs")),
        CodeSyntaxLanguage::Rust
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("c++")),
        CodeSyntaxLanguage::CFamily
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("objc")),
        CodeSyntaxLanguage::CFamily
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("ts{1,4}")),
        CodeSyntaxLanguage::TypeScript
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("python title")),
        CodeSyntaxLanguage::Python
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("golang")),
        CodeSyntaxLanguage::Go
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("yml")),
        CodeSyntaxLanguage::Yaml
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("shell")),
        CodeSyntaxLanguage::Shell
    );
    assert_eq!(
        CodeSyntaxLanguage::detect_language_hint(Some("not-a-language")),
        CodeSyntaxLanguage::Plain
    );
}

#[test]
fn swift_sample() {
    let source = "\
@MainActor
func hello() -> String {
    let count = 1_000
    let note = \"你好🎉\"
    return count // done
}";
    let pieces = spans(source, CodeSyntaxLanguage::Swift);
    assert_eq!(pieces.get("@MainActor"), Some(&CodeTokenKind::Attribute));
    assert_eq!(pieces.get("func"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("hello"), Some(&CodeTokenKind::Function));
    assert_eq!(pieces.get("String"), Some(&CodeTokenKind::Type));
    assert_eq!(pieces.get("let"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("1_000"), Some(&CodeTokenKind::Number));
    assert_eq!(pieces.get("\"你好🎉\""), Some(&CodeTokenKind::String));
    assert_eq!(pieces.get("// done"), Some(&CodeTokenKind::Comment));
    assert_valid(source, CodeSyntaxLanguage::Swift);
}

#[test]
fn swift_comments_and_raw_strings() {
    let nested = "/* outer /* inner */ still */ let x = 1\n";
    assert_eq!(
        spans(nested, CodeSyntaxLanguage::Swift).get("/* outer /* inner */ still */"),
        Some(&CodeTokenKind::Comment)
    );
    assert_eq!(
        spans(nested, CodeSyntaxLanguage::Swift).get("let"),
        Some(&CodeTokenKind::Keyword)
    );
    assert_eq!(spans(nested, CodeSyntaxLanguage::Swift).get("still"), None);

    let raw = "let s = #\"say \"hi\"\"#\n";
    assert_eq!(
        spans(raw, CodeSyntaxLanguage::Swift).get("#\"say \"hi\"\"#"),
        Some(&CodeTokenKind::String)
    );
    let triple = "let s = \"\"\"one\"\"\"\n";
    assert_eq!(
        spans(triple, CodeSyntaxLanguage::Swift).get("\"\"\"one\"\"\""),
        Some(&CodeTokenKind::String)
    );
}

#[test]
fn rust_lifetime_and_raw_string() {
    let source = "fn take(x: &'a str) -> &'a str { x }\n";
    assert_valid(source, CodeSyntaxLanguage::Rust);
    let pieces = spans(source, CodeSyntaxLanguage::Rust);
    assert_eq!(pieces.get("fn"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("take"), Some(&CodeTokenKind::Function));
    assert_eq!(pieces.get("'a"), Some(&CodeTokenKind::Type));
    assert_eq!(pieces.get("str"), Some(&CodeTokenKind::Type));
    assert!(!pieces.keys().any(|key| key.contains("'a str")));

    let raw = "let s = r#\"hello \"world\"\"#;\n";
    assert_eq!(
        spans(raw, CodeSyntaxLanguage::Rust).get("r#\"hello \"world\"\"#"),
        Some(&CodeTokenKind::String)
    );
    let derived = "#[derive(Debug)]\nstruct Planet { name: String }\n";
    let derived_spans = spans(derived, CodeSyntaxLanguage::Rust);
    assert_eq!(
        derived_spans.get("#[derive(Debug)]"),
        Some(&CodeTokenKind::Attribute)
    );
    assert_eq!(derived_spans.get("Planet"), Some(&CodeTokenKind::Type));
    assert_eq!(derived_spans.get("String"), Some(&CodeTokenKind::Type));
}

#[test]
fn json_keys() {
    let source = "\
{
  \"name\": \"Mizar\",
  \"count\": 12,
  \"ok\": true,
  \"extra\": null
}";
    let pieces = spans(source, CodeSyntaxLanguage::Json);
    assert_eq!(pieces.get("\"name\""), Some(&CodeTokenKind::Property));
    assert_eq!(pieces.get("\"Mizar\""), Some(&CodeTokenKind::String));
    assert_eq!(pieces.get("12"), Some(&CodeTokenKind::Number));
    assert_eq!(pieces.get("true"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("null"), Some(&CodeTokenKind::Keyword));
    assert_valid(source, CodeSyntaxLanguage::Json);
}

#[test]
fn yaml_and_toml() {
    let yaml = "\
# server
name: mizar
port: 8080
debug: true";
    let yaml_spans = spans(yaml, CodeSyntaxLanguage::Yaml);
    assert_eq!(yaml_spans.get("# server"), Some(&CodeTokenKind::Comment));
    assert_eq!(yaml_spans.get("name"), Some(&CodeTokenKind::Property));
    assert_eq!(yaml_spans.get("8080"), Some(&CodeTokenKind::Number));
    assert_eq!(yaml_spans.get("true"), Some(&CodeTokenKind::Keyword));

    let toml = "\
# app
[package]
name = \"mizar\"
authors = [\"a\"]";
    let toml_spans = spans(toml, CodeSyntaxLanguage::Toml);
    assert_eq!(toml_spans.get("# app"), Some(&CodeTokenKind::Comment));
    assert_eq!(toml_spans.get("[package]"), Some(&CodeTokenKind::Tag));
    assert_eq!(toml_spans.get("name"), Some(&CodeTokenKind::Property));
    assert_eq!(toml_spans.get("\"mizar\""), Some(&CodeTokenKind::String));
    assert_valid(yaml, CodeSyntaxLanguage::Yaml);
    assert_valid(toml, CodeSyntaxLanguage::Toml);
}

#[test]
fn html_and_css() {
    let html = "\
<!-- note -->
<view id=\"main\" hidden>Hi</view>";
    let html_spans = spans(html, CodeSyntaxLanguage::Html);
    assert_eq!(
        html_spans.get("<!-- note -->"),
        Some(&CodeTokenKind::Comment)
    );
    assert_eq!(html_spans.get("view"), Some(&CodeTokenKind::Tag));
    assert_eq!(html_spans.get("id"), Some(&CodeTokenKind::Property));
    assert_eq!(html_spans.get("\"main\""), Some(&CodeTokenKind::String));

    let css = "\
/* card */
@media (min-width: 20px) {
  .card { color: #fff; }
}";
    let css_spans = spans(css, CodeSyntaxLanguage::Css);
    assert_eq!(css_spans.get("/* card */"), Some(&CodeTokenKind::Comment));
    assert_eq!(css_spans.get("@media"), Some(&CodeTokenKind::Keyword));
    assert_eq!(css_spans.get(".card"), Some(&CodeTokenKind::Tag));
    assert_eq!(css_spans.get("color"), Some(&CodeTokenKind::Property));
    assert_eq!(css_spans.get("#fff"), Some(&CodeTokenKind::Number));
    assert_eq!(css_spans.get("20px"), Some(&CodeTokenKind::Number));
    assert_valid(html, CodeSyntaxLanguage::Html);
    assert_valid(css, CodeSyntaxLanguage::Css);
}

#[test]
fn diff_lines() {
    let source = "\
diff --git a/App.swift b/App.swift
--- a/App.swift
+++ b/App.swift
@@ -1,2 +1,3 @@
 same
-old
+new";
    let pieces = spans(source, CodeSyntaxLanguage::Diff);
    assert_eq!(
        pieces.get("diff --git a/App.swift b/App.swift"),
        Some(&CodeTokenKind::Comment)
    );
    assert_eq!(pieces.get("--- a/App.swift"), Some(&CodeTokenKind::Comment));
    assert_eq!(pieces.get("+++ b/App.swift"), Some(&CodeTokenKind::Comment));
    assert_eq!(
        pieces.get("@@ -1,2 +1,3 @@"),
        Some(&CodeTokenKind::DiffHunk)
    );
    assert_eq!(pieces.get("-old"), Some(&CodeTokenKind::DiffDeletion));
    assert_eq!(pieces.get("+new"), Some(&CodeTokenKind::DiffAddition));
    assert_valid(source, CodeSyntaxLanguage::Diff);
}

#[test]
fn shell_script() {
    let source = "\
# build
export NAME=\"mizar\"
if [ -n \"$HOME\" ]; then
  echo $HOME
  echo ${NAME}
fi";
    let pieces = spans(source, CodeSyntaxLanguage::Shell);
    assert_eq!(pieces.get("# build"), Some(&CodeTokenKind::Comment));
    assert_eq!(pieces.get("export"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("if"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("then"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("fi"), Some(&CodeTokenKind::Keyword));
    assert_eq!(pieces.get("$HOME"), Some(&CodeTokenKind::Property));
    assert_eq!(pieces.get("${NAME}"), Some(&CodeTokenKind::Property));
    assert_eq!(pieces.get("\"mizar\""), Some(&CodeTokenKind::String));
    assert_valid(source, CodeSyntaxLanguage::Shell);
}

#[test]
fn more_languages() {
    let python = "@decorator\ndef greet(name: str) -> str:\n    return f\"hi\"  # note\n";
    let python_spans = spans(python, CodeSyntaxLanguage::Python);
    assert_eq!(
        python_spans.get("@decorator"),
        Some(&CodeTokenKind::Attribute)
    );
    assert_eq!(python_spans.get("def"), Some(&CodeTokenKind::Keyword));
    assert_eq!(python_spans.get("greet"), Some(&CodeTokenKind::Function));
    assert_eq!(python_spans.get("str"), Some(&CodeTokenKind::Type));
    assert_eq!(python_spans.get("# note"), Some(&CodeTokenKind::Comment));

    let sql = "SELECT name FROM users WHERE id = 10; -- tail\n";
    let sql_spans = spans(sql, CodeSyntaxLanguage::Sql);
    assert_eq!(sql_spans.get("SELECT"), Some(&CodeTokenKind::Keyword));
    assert_eq!(sql_spans.get("FROM"), Some(&CodeTokenKind::Keyword));
    assert_eq!(sql_spans.get("-- tail"), Some(&CodeTokenKind::Comment));
    assert_eq!(sql_spans.get("10"), Some(&CodeTokenKind::Number));

    let go = "func main() {\n\tmsg := `raw`\n\tprintln(msg)\n}\n";
    let go_spans = spans(go, CodeSyntaxLanguage::Go);
    assert_eq!(go_spans.get("func"), Some(&CodeTokenKind::Keyword));
    assert_eq!(go_spans.get("main"), Some(&CodeTokenKind::Function));
    assert_eq!(go_spans.get("`raw`"), Some(&CodeTokenKind::String));

    let docker = "FROM swift:6\nRUN echo \"hi\"\n# done\n";
    let docker_spans = spans(docker, CodeSyntaxLanguage::Dockerfile);
    assert_eq!(docker_spans.get("FROM"), Some(&CodeTokenKind::Keyword));
    assert_eq!(docker_spans.get("RUN"), Some(&CodeTokenKind::Keyword));
    assert_eq!(docker_spans.get("\"hi\""), Some(&CodeTokenKind::String));
    assert_eq!(docker_spans.get("# done"), Some(&CodeTokenKind::Comment));

    let make = "NAME = mizar\nbuild: \n\techo $(NAME)\n";
    let make_spans = spans(make, CodeSyntaxLanguage::Makefile);
    assert_eq!(make_spans.get("NAME"), Some(&CodeTokenKind::Property));
    assert_eq!(make_spans.get("build"), Some(&CodeTokenKind::Tag));
    assert_eq!(make_spans.get("$(NAME)"), Some(&CodeTokenKind::Property));

    let combined = format!("{python}{sql}{go}{docker}{make}<item>1</item>\n");
    for language in [
        CodeSyntaxLanguage::Python,
        CodeSyntaxLanguage::Sql,
        CodeSyntaxLanguage::Go,
        CodeSyntaxLanguage::Dockerfile,
        CodeSyntaxLanguage::Makefile,
        CodeSyntaxLanguage::Java,
        CodeSyntaxLanguage::Kotlin,
        CodeSyntaxLanguage::JavaScript,
        CodeSyntaxLanguage::CFamily,
        CodeSyntaxLanguage::Markdown,
    ] {
        assert_valid(&combined, language);
    }
}

#[test]
fn byte_budget() {
    let line = format!("// {}\n", "a".repeat(20));
    assert_eq!(line.len(), 24);
    let source = line.repeat(20);
    let tokens = CodeSyntaxHighlighter::tokenize_with_limit(&source, CodeSyntaxLanguage::Swift, 50);
    let end = tokens
        .iter()
        .map(|token| token.utf16_location + token.utf16_length)
        .max()
        .unwrap_or(0);
    assert_eq!(end, 47);
    assert_eq!(tokens.len(), 2);
    assert!(tokens
        .iter()
        .all(|token| token.kind == CodeTokenKind::Comment));
    assert!(
        CodeSyntaxHighlighter::tokenize_with_limit(&source, CodeSyntaxLanguage::Swift, 0)
            .is_empty()
    );
    assert!(CodeSyntaxHighlighter::tokenize("let x = 1\n", CodeSyntaxLanguage::Plain).is_empty());
}

#[test]
fn utf16_ranges() {
    let source = "let s = \"a🎉b\" // 注释\nlet n = 0xFF\n";
    assert_valid(source, CodeSyntaxLanguage::Swift);
    let tokens = CodeSyntaxHighlighter::tokenize(source, CodeSyntaxLanguage::Swift);
    let string_token = tokens
        .iter()
        .find(|token| token_text(source, token) == "\"a🎉b\"");
    assert_eq!(
        string_token.map(|token| token.kind),
        Some(CodeTokenKind::String)
    );
    let comment = tokens
        .iter()
        .find(|token| token_text(source, token).starts_with("//"));
    assert_eq!(
        comment.map(|token| token.kind),
        Some(CodeTokenKind::Comment)
    );
    assert_eq!(
        spans(source, CodeSyntaxLanguage::Swift).get("0xFF"),
        Some(&CodeTokenKind::Number)
    );
}

#[test]
fn punctuation_soup() {
    let source = "/* \" \\\\ ' @ # $ { } < > \\n */\n".repeat(30);
    for language in CodeSyntaxLanguage::ALL {
        assert_valid(&source, language);
    }
}
