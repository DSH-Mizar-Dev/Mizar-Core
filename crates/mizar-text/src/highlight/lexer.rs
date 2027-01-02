//! One left-to-right walk. Every branch advances `index`.

use super::lexicon::{self, contains};
use super::{CodeSyntaxLanguage, CodeTokenKind, CodeTokenSpan};

const NEWLINE: u16 = 10;
const TAB: u16 = 9;
const CR: u16 = 13;
const SPACE: u16 = 32;
const HASH: u16 = 35;
const DOLLAR: u16 = 36;
const PERCENT: u16 = 37;
const APOS: u16 = 39;
const LPAREN: u16 = 40;
const RPAREN: u16 = 41;
const STAR: u16 = 42;
const PLUS: u16 = 43;
const MINUS: u16 = 45;
const DOT: u16 = 46;
const SLASH: u16 = 47;
const ZERO: u16 = 48;
const ONE: u16 = 49;
const SEVEN: u16 = 55;
const NINE: u16 = 57;
const COLON: u16 = 58;
const LT: u16 = 60;
const EQUAL: u16 = 61;
const GT: u16 = 62;
const QUESTION: u16 = 63;
const AT: u16 = 64;
const UPPER_A: u16 = 65;
const UPPER_B: u16 = 66;
const UPPER_E: u16 = 69;
const UPPER_F: u16 = 70;
const UPPER_O: u16 = 79;
const UPPER_X: u16 = 88;
const UPPER_Z: u16 = 90;
const LBRACK: u16 = 91;
const BACKSLASH: u16 = 92;
const RBRACK: u16 = 93;
const UNDERSCORE: u16 = 95;
const BACKTICK: u16 = 96;
const LOWER_A: u16 = 97;
const LOWER_B: u16 = 98;
const LOWER_E: u16 = 101;
const LOWER_F: u16 = 102;
const LOWER_O: u16 = 111;
const LOWER_R: u16 = 114;
const LOWER_X: u16 = 120;
const LOWER_Z: u16 = 122;
const LBRACE: u16 = 123;
const RBRACE: u16 = 125;
const BANG: u16 = 33;
const QUOTE: u16 = 34;

pub(super) struct Lexer {
    units: Vec<u16>,
    language: CodeSyntaxLanguage,
    index: isize,
    tokens: Vec<CodeTokenSpan>,
}

impl Lexer {
    pub(super) fn tokenize(source: &str, language: CodeSyntaxLanguage) -> Vec<CodeTokenSpan> {
        let mut lexer = Self {
            units: source.encode_utf16().collect(),
            language,
            index: 0,
            tokens: Vec::new(),
        };
        lexer.run();
        lexer.tokens
    }

    fn length(&self) -> isize {
        self.units.len() as isize
    }

    fn run(&mut self) {
        match self.language {
            CodeSyntaxLanguage::Plain => {}
            CodeSyntaxLanguage::Json => self.scan_json(),
            CodeSyntaxLanguage::Yaml => self.scan_yaml(),
            CodeSyntaxLanguage::Toml => self.scan_toml(),
            CodeSyntaxLanguage::Html => self.scan_html(),
            CodeSyntaxLanguage::Css => self.scan_css(),
            CodeSyntaxLanguage::Diff => self.scan_diff(),
            CodeSyntaxLanguage::Markdown => self.scan_markdown(),
            CodeSyntaxLanguage::Shell => self.scan_shell(),
            CodeSyntaxLanguage::Dockerfile => self.scan_dockerfile(),
            CodeSyntaxLanguage::Makefile => self.scan_makefile(),
            CodeSyntaxLanguage::Swift
            | CodeSyntaxLanguage::Rust
            | CodeSyntaxLanguage::TypeScript
            | CodeSyntaxLanguage::JavaScript
            | CodeSyntaxLanguage::Python
            | CodeSyntaxLanguage::Go
            | CodeSyntaxLanguage::CFamily
            | CodeSyntaxLanguage::Java
            | CodeSyntaxLanguage::Kotlin
            | CodeSyntaxLanguage::Sql => self.scan_code(),
        }
    }

    fn scan_json(&mut self) {
        while self.index < self.length() {
            let before = self.index;
            self.skip_whitespace();
            if self.index >= self.length() {
                break;
            }
            let c = self.at(self.index);
            if c == SLASH && self.at(self.index + 1) == SLASH {
                self.scan_line_comment();
            } else if c == SLASH && self.at(self.index + 1) == STAR {
                self.scan_block_comment(false);
            } else if c == QUOTE {
                let start = self.index;
                self.scan_delimited(QUOTE, false, true, false, false);
                let end = self.index;
                let saved = self.index;
                self.skip_inline_space();
                if self.at(self.index) == COLON {
                    self.emit(CodeTokenKind::Property, start, end);
                } else {
                    self.index = saved;
                    self.emit(CodeTokenKind::String, start, end);
                }
            } else if c == MINUS || self.is_digit(c) {
                let _ = self.scan_number(true, false);
            } else if is_ident_start(c) {
                let start = self.index;
                self.scan_ident_body();
                let word = self.slice(start, self.index);
                if word == "true" || word == "false" || word == "null" {
                    self.emit(CodeTokenKind::Keyword, start, self.index);
                }
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn scan_yaml(&mut self) {
        while self.index < self.length() {
            let before = self.index;
            if self.at_line_content_start() && (self.starts("---") || self.starts("...")) {
                self.scan_until_newline();
                self.emit(CodeTokenKind::Tag, before, self.index);
                self.consume_newline();
                continue;
            }
            let c = self.at(self.index);
            if c == HASH {
                self.scan_line_comment();
            } else if c == QUOTE || c == APOS {
                let start = self.index;
                self.scan_delimited(c, false, c == QUOTE, true, false);
                let end = self.index;
                let saved = self.index;
                self.skip_inline_space();
                if self.at(self.index) == COLON {
                    self.emit(CodeTokenKind::Property, start, end);
                } else {
                    self.index = saved;
                    self.emit(CodeTokenKind::String, start, end);
                }
            } else if (c == MINUS && self.is_digit(self.at(self.index + 1))) || self.is_digit(c) {
                let _ = self.scan_number(true, false);
            } else if is_ident_start(c) {
                let start = self.index;
                self.scan_ident_body();
                let word = self.slice(start, self.index);
                let saved = self.index;
                self.skip_inline_space();
                if self.at(self.index) == COLON {
                    self.emit(CodeTokenKind::Property, start, saved);
                } else if contains(lexicon::YAML_WORDS, &word) {
                    self.index = saved;
                    self.emit(CodeTokenKind::Keyword, start, saved);
                } else {
                    self.index = saved;
                }
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn scan_toml(&mut self) {
        while self.index < self.length() {
            let before = self.index;
            let c = self.at(self.index);
            if c == HASH {
                self.scan_line_comment();
            } else if c == LBRACK && self.at_line_content_start() {
                let start = self.index;
                self.index += 1;
                if self.at(self.index) == LBRACK {
                    self.index += 1;
                }
                while self.index < self.length()
                    && self.at(self.index) != RBRACK
                    && self.at(self.index) != NEWLINE
                    && self.at(self.index) != CR
                {
                    self.index += 1;
                }
                if self.at(self.index) == RBRACK {
                    self.index += 1;
                }
                if self.at(self.index) == RBRACK {
                    self.index += 1;
                }
                self.emit(CodeTokenKind::Tag, start, self.index);
            } else if c == QUOTE || c == APOS {
                let triple = self.at(self.index + 1) == c && self.at(self.index + 2) == c;
                let start = self.index;
                self.scan_delimited(c, triple, c == QUOTE, !triple, false);
                let end = self.index;
                let saved = self.index;
                self.skip_inline_space();
                if self.at(self.index) == EQUAL {
                    self.emit(CodeTokenKind::Property, start, end);
                } else {
                    self.index = saved;
                    self.emit(CodeTokenKind::String, start, end);
                }
            } else if self.is_digit(c)
                || (c == MINUS && self.is_digit(self.at(self.index + 1)))
                || (c == PLUS && self.is_digit(self.at(self.index + 1)))
            {
                let _ = self.scan_number(true, false);
            } else if is_ident_start(c) {
                let start = self.index;
                self.scan_ident_body();
                while self.at(self.index) == DOT && is_ident_start(self.at(self.index + 1)) {
                    self.index += 1;
                    self.scan_ident_body();
                }
                let word = self.slice(start, self.index);
                let saved = self.index;
                self.skip_inline_space();
                if self.at(self.index) == EQUAL {
                    self.emit(CodeTokenKind::Property, start, saved);
                } else if word == "true" || word == "false" {
                    self.index = saved;
                    self.emit(CodeTokenKind::Keyword, start, saved);
                } else {
                    self.index = saved;
                }
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn scan_html(&mut self) {
        while self.index < self.length() {
            let before = self.index;
            if self.starts("<!--") {
                let start = self.index;
                self.index += 4;
                let mut closed = false;
                while self.index + 2 < self.length() {
                    if self.at(self.index) == MINUS
                        && self.at(self.index + 1) == MINUS
                        && self.at(self.index + 2) == GT
                    {
                        self.index += 3;
                        closed = true;
                        break;
                    }
                    self.index += 1;
                }
                if !closed {
                    self.index = self.length();
                }
                self.emit(CodeTokenKind::Comment, start, self.index);
            } else if self.at(self.index) == LT {
                self.scan_tag();
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn scan_tag(&mut self) {
        let start = self.index;
        self.index += 1;
        if self.at(self.index) == SLASH {
            self.index += 1;
        }
        if self.at(self.index) == BANG || self.at(self.index) == QUESTION {
            while self.index < self.length() && self.at(self.index) != GT {
                self.index += 1;
            }
            if self.index < self.length() {
                self.index += 1;
            }
            self.emit(CodeTokenKind::Keyword, start, self.index);
            return;
        }
        let name_start = self.index;
        self.scan_tag_name();
        if self.index > name_start {
            self.emit(CodeTokenKind::Tag, name_start, self.index);
        }
        while self.index < self.length() && self.at(self.index) != GT {
            let c = self.at(self.index);
            if c == QUOTE || c == APOS {
                self.scan_delimited(c, false, false, false, true);
            } else if c == EQUAL || c == SLASH || is_space(c) {
                self.index += 1;
            } else {
                let attr = self.index;
                while self.index < self.length() {
                    let d = self.at(self.index);
                    if d == EQUAL || d == GT || d == SLASH || is_space(d) {
                        break;
                    }
                    self.index += 1;
                }
                if self.index > attr {
                    self.emit(CodeTokenKind::Property, attr, self.index);
                }
            }
        }
        if self.at(self.index) == GT {
            self.index += 1;
        }
    }

    fn scan_css(&mut self) {
        let mut depth = 0isize;
        let mut expecting_property = false;
        while self.index < self.length() {
            let before = self.index;
            let c = self.at(self.index);
            if c == SLASH && self.at(self.index + 1) == STAR {
                self.scan_block_comment(false);
            } else if c == SLASH && self.at(self.index + 1) == SLASH {
                self.scan_line_comment();
            } else if c == QUOTE || c == APOS {
                self.scan_delimited(c, false, true, true, true);
            } else if c == AT && is_ident_start(self.at(self.index + 1)) {
                let start = self.index;
                self.index += 1;
                self.scan_ident_body();
                self.emit(CodeTokenKind::Keyword, start, self.index);
            } else if c == HASH {
                if depth > 0
                    && !expecting_property
                    && matches!(self.hex_run_length(self.index + 1), Some(3 | 4 | 6 | 8))
                {
                    let start = self.index;
                    let run = self.hex_run_length(self.index + 1).unwrap_or(0);
                    self.index += 1 + run;
                    self.emit(CodeTokenKind::Number, start, self.index);
                } else {
                    let start = self.index;
                    self.index += 1;
                    self.scan_ident_body();
                    self.emit(CodeTokenKind::Tag, start, self.index);
                }
            } else if c == LBRACE {
                depth += 1;
                expecting_property = true;
                self.index += 1;
            } else if c == RBRACE {
                depth = depth.max(0) - if depth > 0 { 1 } else { 0 };
                expecting_property = false;
                self.index += 1;
            } else if c == 59 {
                // ';'
                expecting_property = depth > 0;
                self.index += 1;
            } else if c == COLON && depth > 0 && expecting_property {
                expecting_property = false;
                self.index += 1;
            } else if self.is_digit(c)
                || (c == DOT && self.is_digit(self.at(self.index + 1)))
                || (c == MINUS && self.is_digit(self.at(self.index + 1)))
            {
                let _ = self.scan_number(true, true);
            } else if is_ident_start(c) || c == DOT || c == STAR {
                let start = self.index;
                if c == DOT || c == STAR {
                    self.index += 1;
                }
                self.scan_ident_body();
                if self.colon_introduces_value() {
                    self.emit(CodeTokenKind::Property, start, self.index);
                } else if depth == 0 || expecting_property {
                    self.emit(CodeTokenKind::Tag, start, self.index);
                } else if contains(lexicon::CSS_VALUE_WORDS, &self.slice(start, self.index)) {
                    self.emit(CodeTokenKind::Keyword, start, self.index);
                }
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn colon_introduces_value(&self) -> bool {
        let mut cursor = self.index;
        let mut seen_colon = false;
        let mut looked = 0isize;
        while cursor < self.length() && looked < 160 {
            looked += 1;
            let c = self.at(cursor);
            if is_space(c) || c == NEWLINE || c == CR {
                cursor += 1;
                continue;
            }
            if !seen_colon {
                if c != COLON {
                    return false;
                }
                seen_colon = true;
                cursor += 1;
                continue;
            }
            if c == LBRACE {
                return false;
            }
            if c == 59 || c == RBRACE || c == RPAREN {
                return true;
            }
            cursor += 1;
        }
        seen_colon
    }

    fn scan_diff(&mut self) {
        while self.index < self.length() {
            let start = self.index;
            self.scan_until_newline();
            let line = self.slice(start, self.index);
            let kind = if line.starts_with("@@") {
                Some(CodeTokenKind::DiffHunk)
            } else if line.starts_with("diff ")
                || line.starts_with("index ")
                || line.starts_with("---")
                || line.starts_with("+++")
            {
                Some(CodeTokenKind::Comment)
            } else if line.starts_with('+') {
                Some(CodeTokenKind::DiffAddition)
            } else if line.starts_with('-') {
                Some(CodeTokenKind::DiffDeletion)
            } else {
                None
            };
            if let Some(kind) = kind {
                if self.index > start {
                    self.emit(kind, start, self.index);
                }
            }
            self.consume_newline();
        }
    }

    fn scan_markdown(&mut self) {
        while self.index < self.length() {
            let before = self.index;
            if self.at_line_content_start() && self.at(self.index) == HASH {
                let start = self.index;
                while self.at(self.index) == HASH {
                    self.index += 1;
                }
                self.emit(CodeTokenKind::Keyword, start, self.index);
            } else if self.at_line_content_start() && self.starts("```") {
                let start = self.index;
                self.scan_until_newline();
                self.emit(CodeTokenKind::Attribute, start, self.index);
                self.consume_newline();
            } else if self.at(self.index) == BACKTICK {
                self.scan_delimited(BACKTICK, false, false, true, true);
            } else if self.at(self.index) == LT && self.starts("<!--") {
                let start = self.index;
                self.index += 4;
                let mut closed = false;
                while self.index + 2 < self.length() {
                    if self.at(self.index) == MINUS
                        && self.at(self.index + 1) == MINUS
                        && self.at(self.index + 2) == GT
                    {
                        self.index += 3;
                        closed = true;
                        break;
                    }
                    self.index += 1;
                }
                if !closed {
                    self.index = self.length();
                }
                self.emit(CodeTokenKind::Comment, start, self.index);
            } else if self.at(self.index) == LBRACK {
                self.index += 1;
                while self.index < self.length()
                    && self.at(self.index) != RBRACK
                    && self.at(self.index) != NEWLINE
                {
                    self.index += 1;
                }
                if self.at(self.index) == RBRACK {
                    self.index += 1;
                }
                if self.at(self.index) == LPAREN {
                    let start = self.index + 1;
                    self.index += 1;
                    while self.index < self.length()
                        && self.at(self.index) != RPAREN
                        && self.at(self.index) != NEWLINE
                    {
                        self.index += 1;
                    }
                    if self.index > start {
                        self.emit(CodeTokenKind::Property, start, self.index);
                    }
                    if self.at(self.index) == RPAREN {
                        self.index += 1;
                    }
                }
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn scan_shell(&mut self) {
        while self.index < self.length() {
            let before = self.index;
            let c = self.at(self.index);
            if c == HASH {
                self.scan_line_comment();
            } else if c == APOS {
                self.scan_delimited(APOS, false, false, true, true);
            } else if c == QUOTE {
                self.scan_delimited(QUOTE, false, true, true, true);
            } else if c == BACKTICK {
                self.scan_delimited(BACKTICK, false, true, false, true);
            } else if c == DOLLAR {
                self.scan_dollar();
            } else if self.is_digit(c) {
                let _ = self.scan_number(false, false);
            } else if is_ident_start(c) {
                self.classify_ident(lexicon::SHELL_WORDS, &[], false);
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn scan_dollar(&mut self) {
        let start = self.index;
        self.index += 1;
        if self.at(self.index) == LBRACE {
            self.index += 1;
            while self.index < self.length()
                && self.at(self.index) != RBRACE
                && self.at(self.index) != NEWLINE
            {
                self.index += 1;
            }
            if self.at(self.index) == RBRACE {
                self.index += 1;
            }
            self.emit(CodeTokenKind::Property, start, self.index);
            return;
        }
        if self.at(self.index) == LPAREN {
            self.index += 1;
            let mut depth = 1isize;
            while self.index < self.length()
                && depth > 0
                && self.at(self.index) != NEWLINE
                && self.at(self.index) != CR
            {
                if self.at(self.index) == LPAREN {
                    depth += 1;
                } else if self.at(self.index) == RPAREN {
                    depth -= 1;
                }
                if depth > 0 {
                    self.index += 1;
                } else {
                    self.index += 1;
                    break;
                }
            }
            self.emit(CodeTokenKind::Property, start, self.index);
            return;
        }
        let c = self.at(self.index);
        if c == HASH
            || c == AT
            || c == QUESTION
            || c == DOLLAR
            || c == BANG
            || c == STAR
            || c == MINUS
            || self.is_digit(c)
        {
            self.index += 1;
            self.emit(CodeTokenKind::Property, start, self.index);
            return;
        }
        if is_ident_start(c) {
            self.scan_ident_body();
            self.emit(CodeTokenKind::Property, start, self.index);
        }
    }

    fn scan_dockerfile(&mut self) {
        while self.index < self.length() {
            self.skip_inline_space();
            if self.index >= self.length() {
                break;
            }
            if self.at(self.index) == NEWLINE || self.at(self.index) == CR {
                self.consume_newline();
                continue;
            }
            if self.at(self.index) == HASH {
                self.scan_line_comment();
                continue;
            }
            let line_start = self.index;
            if is_ident_start(self.at(self.index)) {
                let start = self.index;
                self.scan_ident_body();
                let word = self.slice(start, self.index).to_lowercase();
                if contains(lexicon::DOCKER_WORDS, &word) {
                    self.emit(CodeTokenKind::Keyword, start, self.index);
                }
            }
            while self.index < self.length()
                && self.at(self.index) != NEWLINE
                && self.at(self.index) != CR
            {
                let before = self.index;
                let c = self.at(self.index);
                if c == HASH {
                    self.scan_line_comment();
                } else if c == QUOTE || c == APOS {
                    self.scan_delimited(c, false, true, true, true);
                } else if is_ident_start(c) {
                    let word_start = self.index;
                    self.scan_ident_body();
                    let word = self.slice(word_start, self.index).to_lowercase();
                    if contains(lexicon::DOCKER_WORDS, &word) {
                        self.emit(CodeTokenKind::Keyword, word_start, self.index);
                    }
                } else {
                    self.index += 1;
                }
                if self.index == before {
                    self.index += 1;
                }
            }
            if self.index == line_start {
                self.index += 1;
            }
        }
    }

    fn scan_makefile(&mut self) {
        while self.index < self.length() {
            let line = self.index;
            if self.at(self.index) == TAB {
                self.scan_makefile_recipe();
                continue;
            }
            self.skip_inline_space();
            if self.index >= self.length() {
                break;
            }
            if self.at(self.index) == NEWLINE || self.at(self.index) == CR {
                self.consume_newline();
                continue;
            }
            if self.at(self.index) == HASH {
                self.scan_line_comment();
                self.consume_newline();
                continue;
            }
            if self.at(self.index) == DOT && is_ident_start(self.at(self.index + 1)) {
                let start = self.index;
                self.index += 1;
                self.scan_ident_body();
                self.emit(CodeTokenKind::Keyword, start, self.index);
                self.scan_until_newline();
                self.consume_newline();
                continue;
            }
            let content_start = self.index;
            let mut cursor = self.index;
            let mut saw_assign = false;
            let mut assign_at = 0isize;
            let mut colon_at = -1isize;
            while cursor < self.length()
                && self.at(cursor) != NEWLINE
                && self.at(cursor) != CR
                && self.at(cursor) != HASH
            {
                if self.at(cursor) == EQUAL
                    || (self.at(cursor) == COLON && self.at(cursor + 1) == EQUAL)
                    || (self.at(cursor) == PLUS && self.at(cursor + 1) == EQUAL)
                    || (self.at(cursor) == QUESTION && self.at(cursor + 1) == EQUAL)
                {
                    saw_assign = true;
                    assign_at = cursor;
                    break;
                }
                if self.at(cursor) == COLON && colon_at < 0 {
                    colon_at = cursor;
                }
                cursor += 1;
            }
            if saw_assign {
                self.emit(
                    CodeTokenKind::Property,
                    content_start,
                    self.trimmed_end(content_start, assign_at),
                );
                self.index = assign_at;
                while self.index < self.length()
                    && self.at(self.index) != NEWLINE
                    && self.at(self.index) != CR
                    && self.at(self.index) != EQUAL
                {
                    self.index += 1;
                }
                if self.at(self.index) == EQUAL {
                    self.index += 1;
                }
                self.scan_makefile_rest_of_line();
            } else if colon_at >= 0 {
                let target_end = self.trimmed_end(content_start, colon_at);
                if target_end > content_start {
                    self.emit(CodeTokenKind::Tag, content_start, target_end);
                }
                self.index = colon_at + 1;
                self.scan_makefile_rest_of_line();
            } else if is_ident_start(self.at(self.index)) {
                self.classify_ident(lexicon::MAKE_WORDS, &[], false);
                self.scan_makefile_rest_of_line();
            } else {
                self.scan_makefile_rest_of_line();
            }
            if self.index == line {
                self.index += 1;
            }
        }
    }

    fn scan_makefile_recipe(&mut self) {
        while self.index < self.length()
            && self.at(self.index) != NEWLINE
            && self.at(self.index) != CR
        {
            let before = self.index;
            if self.at(self.index) == HASH {
                self.scan_line_comment();
            } else if self.at(self.index) == DOLLAR {
                self.scan_dollar();
            } else if self.at(self.index) == QUOTE || self.at(self.index) == APOS {
                let quote = self.at(self.index);
                self.scan_delimited(quote, false, true, true, true);
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
        self.consume_newline();
    }

    fn scan_makefile_rest_of_line(&mut self) {
        while self.index < self.length()
            && self.at(self.index) != NEWLINE
            && self.at(self.index) != CR
        {
            let before = self.index;
            let c = self.at(self.index);
            if c == HASH {
                self.scan_line_comment();
            } else if c == DOLLAR {
                self.scan_dollar();
            } else if c == QUOTE || c == APOS {
                self.scan_delimited(c, false, true, true, true);
            } else if is_ident_start(c) {
                self.classify_ident(lexicon::MAKE_WORDS, &[], false);
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
        self.consume_newline();
    }

    fn trimmed_end(&self, start: isize, mut end: isize) -> isize {
        while end > start && is_space(self.at(end - 1)) {
            end -= 1;
        }
        end
    }

    fn scan_code(&mut self) {
        let nested_comments = matches!(
            self.language,
            CodeSyntaxLanguage::Swift | CodeSyntaxLanguage::Rust
        );
        let hash_comments = self.language == CodeSyntaxLanguage::Python;
        let dash_comments = self.language == CodeSyntaxLanguage::Sql;
        while self.index < self.length() {
            let before = self.index;
            let c = self.at(self.index);
            if c == SLASH && self.at(self.index + 1) == SLASH {
                self.scan_line_comment();
            } else if c == SLASH && self.at(self.index + 1) == STAR {
                self.scan_block_comment(nested_comments);
            } else if (hash_comments && c == HASH)
                || (dash_comments && c == MINUS && self.at(self.index + 1) == MINUS)
            {
                self.scan_line_comment();
            } else if self.try_raw_string() || self.try_triple_string() {
                // consumed
            } else if c == QUOTE || (self.single_quote_is_string() && c == APOS) {
                self.scan_delimited(c, false, true, true, true);
            } else if self.backtick_is_string() && c == BACKTICK {
                let raw = self.language == CodeSyntaxLanguage::Go;
                self.scan_delimited(BACKTICK, false, !raw, false, true);
            } else if self.char_quote_language() && c == APOS {
                let _ = self.try_char_or_lifetime();
            } else if self.is_digit(c) || (c == DOT && self.is_digit(self.at(self.index + 1))) {
                let _ = self.scan_number(false, false);
            } else if c == MINUS
                && self.is_digit(self.at(self.index + 1))
                && !is_ident_cont(self.at(self.index - 1))
            {
                let _ = self.scan_number(true, false);
            } else if c == AT
                && (is_ident_start(self.at(self.index + 1))
                    || (self.language == CodeSyntaxLanguage::CFamily
                        && self.at(self.index + 1) == QUOTE))
            {
                if self.language == CodeSyntaxLanguage::CFamily && self.at(self.index + 1) == QUOTE
                {
                    let start = self.index;
                    self.index += 1;
                    self.scan_delimited(QUOTE, false, true, true, false);
                    self.emit(CodeTokenKind::String, start, self.index);
                } else {
                    let start = self.index;
                    self.index += 1;
                    self.scan_ident_body();
                    self.emit(CodeTokenKind::Attribute, start, self.index);
                }
            } else if c == HASH {
                if self.language == CodeSyntaxLanguage::Rust && self.at(self.index + 1) == LBRACK {
                    self.scan_rust_attribute();
                } else if matches!(
                    self.language,
                    CodeSyntaxLanguage::Swift
                        | CodeSyntaxLanguage::CFamily
                        | CodeSyntaxLanguage::Rust
                ) && is_ident_start(self.at(self.index + 1))
                {
                    let start = self.index;
                    self.index += 1;
                    self.scan_ident_body();
                    self.emit(CodeTokenKind::Attribute, start, self.index);
                } else {
                    self.index += 1;
                }
            } else if is_ident_start(c) {
                let (keywords, types) = self.word_sets();
                let ignore_case = self.language == CodeSyntaxLanguage::Sql;
                self.classify_ident(keywords, types, ignore_case);
            } else {
                self.index += 1;
            }
            if self.index == before {
                self.index += 1;
            }
        }
    }

    fn word_sets(&self) -> (&'static [&'static str], &'static [&'static str]) {
        use CodeSyntaxLanguage::{
            CFamily, Go, Java, JavaScript, Kotlin, Python, Rust, Sql, Swift, TypeScript,
        };
        match self.language {
            Swift => (lexicon::SWIFT_WORDS, lexicon::SWIFT_TYPES),
            Rust => (lexicon::RUST_WORDS, lexicon::RUST_TYPES),
            TypeScript => (lexicon::TS_WORDS, lexicon::SCRIPT_TYPES),
            JavaScript => (lexicon::JS_WORDS, lexicon::SCRIPT_TYPES),
            Python => (lexicon::PYTHON_WORDS, lexicon::PYTHON_TYPES),
            Go => (lexicon::GO_WORDS, lexicon::GO_TYPES),
            CFamily => (lexicon::C_WORDS, lexicon::C_TYPES),
            Java => (lexicon::JAVA_WORDS, lexicon::JAVA_TYPES),
            Kotlin => (lexicon::KOTLIN_WORDS, lexicon::KOTLIN_TYPES),
            Sql => (lexicon::SQL_WORDS, &[]),
            _ => (&[], &[]),
        }
    }

    fn classify_ident(&mut self, keywords: &[&str], types: &[&str], case_insensitive: bool) {
        let start = self.index;
        self.scan_ident_body();
        let raw = self.slice(start, self.index);
        let lowered;
        let word = if case_insensitive {
            lowered = raw.to_lowercase();
            lowered.as_str()
        } else {
            raw.as_str()
        };
        if contains(keywords, word) {
            self.emit(CodeTokenKind::Keyword, start, self.index);
            return;
        }
        if self.at(self.index) == LPAREN {
            self.emit(CodeTokenKind::Function, start, self.index);
            return;
        }
        if contains(types, word) || looks_like_type(&raw) {
            self.emit(CodeTokenKind::Type, start, self.index);
        }
    }

    fn try_raw_string(&mut self) -> bool {
        if self.language == CodeSyntaxLanguage::Swift {
            if self.at(self.index) != HASH {
                return false;
            }
            let mut hashes = 0isize;
            let mut cursor = self.index;
            while self.at(cursor) == HASH {
                hashes += 1;
                cursor += 1;
            }
            if hashes > 0 && self.at(cursor) == QUOTE {
                self.scan_swift_or_rust_raw(self.index, hashes, cursor);
                return true;
            }
            return false;
        }
        if self.language == CodeSyntaxLanguage::Rust && self.at(self.index) == LOWER_R {
            let mut cursor = self.index + 1;
            let mut hashes = 0isize;
            while self.at(cursor) == HASH {
                hashes += 1;
                cursor += 1;
            }
            if self.at(cursor) != QUOTE {
                return false;
            }
            self.scan_swift_or_rust_raw(self.index, hashes, cursor);
            return true;
        }
        false
    }

    fn scan_swift_or_rust_raw(&mut self, start: isize, hashes: isize, opening_quote: isize) {
        self.index = opening_quote + 1;
        while self.index < self.length() {
            if self.at(self.index) == QUOTE {
                let mut matched = 0isize;
                let mut cursor = self.index + 1;
                while matched < hashes && self.at(cursor) == HASH {
                    matched += 1;
                    cursor += 1;
                }
                if matched == hashes {
                    self.index = cursor;
                    self.emit(CodeTokenKind::String, start, self.index);
                    return;
                }
            }
            self.index += 1;
        }
        self.emit(CodeTokenKind::String, start, self.index);
    }

    fn try_triple_string(&mut self) -> bool {
        let allows = matches!(
            self.language,
            CodeSyntaxLanguage::Swift
                | CodeSyntaxLanguage::Python
                | CodeSyntaxLanguage::Kotlin
                | CodeSyntaxLanguage::Java
        );
        if !allows {
            return false;
        }
        let c = self.at(self.index);
        if !(c == QUOTE || (self.language == CodeSyntaxLanguage::Python && c == APOS)) {
            return false;
        }
        if !(self.at(self.index + 1) == c && self.at(self.index + 2) == c) {
            return false;
        }
        self.scan_delimited(c, true, true, false, true);
        true
    }

    fn try_char_or_lifetime(&mut self) -> bool {
        if self.at(self.index) != APOS {
            return false;
        }
        let start = self.index;
        if self.language == CodeSyntaxLanguage::Rust && is_ident_start(self.at(self.index + 1)) {
            let mut cursor = self.index + 1;
            while is_ident_cont(self.at(cursor)) {
                cursor += 1;
            }
            if self.at(cursor) != APOS {
                self.index = cursor;
                self.emit(CodeTokenKind::Type, start, self.index);
                return true;
            }
        }
        self.index += 1;
        if self.at(self.index) == BACKSLASH {
            self.index += 1;
            if self.index < self.length() {
                self.index += 1;
            }
        } else if self.index < self.length()
            && self.at(self.index) != APOS
            && self.at(self.index) != NEWLINE
            && self.at(self.index) != CR
        {
            self.index += 1;
        }
        if self.at(self.index) == APOS {
            self.index += 1;
            self.emit(CodeTokenKind::String, start, self.index);
            return true;
        }
        self.index = start + 1;
        true
    }

    fn scan_rust_attribute(&mut self) {
        let start = self.index;
        self.index += 2;
        let mut depth = 1isize;
        while self.index < self.length() && depth > 0 {
            let c = self.at(self.index);
            if c == QUOTE || c == APOS {
                let quote = c;
                self.index += 1;
                while self.index < self.length()
                    && self.at(self.index) != quote
                    && self.at(self.index) != NEWLINE
                {
                    if self.at(self.index) == BACKSLASH {
                        self.index += 2;
                        continue;
                    }
                    self.index += 1;
                }
                if self.at(self.index) == quote {
                    self.index += 1;
                }
                continue;
            }
            if c == LBRACK {
                depth += 1;
            } else if c == RBRACK {
                depth -= 1;
            }
            self.index += 1;
        }
        self.emit(CodeTokenKind::Attribute, start, self.index);
    }

    fn scan_line_comment(&mut self) {
        let start = self.index;
        self.scan_until_newline();
        self.emit(CodeTokenKind::Comment, start, self.index);
    }

    fn scan_block_comment(&mut self, nested: bool) {
        let start = self.index;
        self.index += 2;
        let mut depth = 1isize;
        while self.index < self.length() {
            if nested && self.at(self.index) == SLASH && self.at(self.index + 1) == STAR {
                depth += 1;
                self.index += 2;
                continue;
            }
            if self.at(self.index) == STAR && self.at(self.index + 1) == SLASH {
                depth -= 1;
                self.index += 2;
                if depth == 0 {
                    break;
                }
                continue;
            }
            self.index += 1;
        }
        self.emit(CodeTokenKind::Comment, start, self.index);
    }

    fn scan_delimited(
        &mut self,
        quote: u16,
        triple: bool,
        escapes: bool,
        stop_at_newline: bool,
        record: bool,
    ) {
        let start = self.index;
        let opener = if triple { 3 } else { 1 };
        self.index += opener;
        while self.index < self.length() {
            let c = self.at(self.index);
            if escapes && c == BACKSLASH {
                self.index += 1;
                if self.index < self.length() {
                    self.index += 1;
                }
                continue;
            }
            if c == quote {
                if triple {
                    if self.at(self.index + 1) == quote && self.at(self.index + 2) == quote {
                        self.index += 3;
                        break;
                    }
                    self.index += 1;
                    continue;
                }
                self.index += 1;
                break;
            }
            if stop_at_newline && (c == NEWLINE || c == CR) {
                break;
            }
            self.index += 1;
        }
        if record {
            self.emit(CodeTokenKind::String, start, self.index);
        }
    }

    fn scan_number(&mut self, allow_sign: bool, css_unit: bool) -> bool {
        let start = self.index;
        if allow_sign && (self.at(self.index) == MINUS || self.at(self.index) == PLUS) {
            self.index += 1;
        }
        if self.at(self.index) == ZERO {
            let mark = self.at(self.index + 1);
            let hex = mark == LOWER_X || mark == UPPER_X;
            let binary = mark == LOWER_B || mark == UPPER_B;
            let octal = mark == LOWER_O || mark == UPPER_O;
            if hex || binary || octal {
                self.index += 2;
                let digits = self.index;
                while self.is_radix_digit(self.at(self.index), hex, binary, octal)
                    || (self.at(self.index) == UNDERSCORE
                        && self.is_radix_digit(self.at(self.index + 1), hex, binary, octal))
                {
                    self.index += 1;
                }
                if self.index == digits {
                    self.index = start + 1;
                }
                self.emit(CodeTokenKind::Number, start, self.index);
                return true;
            }
        }
        let mut saw_digit = false;
        while self.is_digit(self.at(self.index))
            || (self.at(self.index) == UNDERSCORE && self.is_digit(self.at(self.index + 1)))
        {
            saw_digit = true;
            self.index += 1;
        }
        if self.at(self.index) == DOT && self.is_digit(self.at(self.index + 1)) {
            self.index += 1;
            while self.is_digit(self.at(self.index))
                || (self.at(self.index) == UNDERSCORE && self.is_digit(self.at(self.index + 1)))
            {
                saw_digit = true;
                self.index += 1;
            }
        }
        if self.at(self.index) == LOWER_E || self.at(self.index) == UPPER_E {
            let mut cursor = self.index + 1;
            if self.at(cursor) == PLUS || self.at(cursor) == MINUS {
                cursor += 1;
            }
            if self.is_digit(self.at(cursor)) {
                self.index = cursor;
                while self.is_digit(self.at(self.index))
                    || (self.at(self.index) == UNDERSCORE && self.is_digit(self.at(self.index + 1)))
                {
                    self.index += 1;
                }
                saw_digit = true;
            }
        }
        if !saw_digit {
            self.index = start;
            return false;
        }
        if css_unit {
            if self.at(self.index) == PERCENT {
                self.index += 1;
            } else if is_ident_start(self.at(self.index)) {
                let unit = self.index;
                let mut cursor = self.index;
                while is_ident_cont(self.at(cursor)) {
                    cursor += 1;
                }
                if cursor - unit <= 6 {
                    self.index = cursor;
                }
            }
        }
        self.emit(CodeTokenKind::Number, start, self.index);
        true
    }

    fn scan_ident_body(&mut self) {
        while is_ident_cont(self.at(self.index)) {
            self.index += 1;
        }
    }

    fn scan_tag_name(&mut self) {
        while self.index < self.length() {
            let c = self.at(self.index);
            if is_ident_cont(c) || c == COLON || c == MINUS || c == DOT {
                self.index += 1;
            } else {
                break;
            }
        }
    }

    fn scan_until_newline(&mut self) {
        while self.index < self.length()
            && self.at(self.index) != NEWLINE
            && self.at(self.index) != CR
        {
            self.index += 1;
        }
    }

    fn consume_newline(&mut self) {
        if self.at(self.index) == CR {
            self.index += 1;
        }
        if self.at(self.index) == NEWLINE {
            self.index += 1;
        }
    }

    fn skip_whitespace(&mut self) {
        while is_space(self.at(self.index))
            || self.at(self.index) == NEWLINE
            || self.at(self.index) == CR
        {
            self.index += 1;
        }
    }

    fn skip_inline_space(&mut self) {
        while is_space(self.at(self.index)) {
            self.index += 1;
        }
    }

    fn emit(&mut self, kind: CodeTokenKind, start: isize, end: isize) {
        if end > start && start >= 0 && end <= self.length() {
            self.tokens.push(CodeTokenSpan {
                kind,
                utf16_location: start as usize,
                utf16_length: (end - start) as usize,
            });
        }
    }

    fn at(&self, i: isize) -> u16 {
        if i < 0 {
            return 0;
        }
        self.units.get(i as usize).copied().unwrap_or(0)
    }

    fn slice(&self, start: isize, end: isize) -> String {
        if end > start && start >= 0 && end <= self.length() {
            String::from_utf16_lossy(&self.units[start as usize..end as usize])
        } else {
            String::new()
        }
    }

    fn starts(&self, prefix: &str) -> bool {
        prefix.encode_utf16().enumerate().all(|(offset, unit)| {
            let cursor = self.index + offset as isize;
            cursor < self.length() && self.at(cursor) == unit
        })
    }

    fn at_line_content_start(&self) -> bool {
        let mut cursor = self.index - 1;
        while cursor >= 0 && is_space(self.at(cursor)) {
            cursor -= 1;
        }
        cursor < 0 || self.at(cursor) == NEWLINE || self.at(cursor) == CR
    }

    fn hex_run_length(&self, start: isize) -> Option<isize> {
        let mut cursor = start;
        while self.is_hex(self.at(cursor)) {
            cursor += 1;
        }
        let count = cursor - start;
        if count > 0 && !self.is_hex(self.at(cursor)) && !is_ident_cont(self.at(cursor)) {
            Some(count)
        } else {
            None
        }
    }

    fn is_digit(&self, c: u16) -> bool {
        (ZERO..=NINE).contains(&c)
    }

    fn is_hex(&self, c: u16) -> bool {
        self.is_digit(c) || (LOWER_A..=LOWER_F).contains(&c) || (UPPER_A..=UPPER_F).contains(&c)
    }

    fn is_radix_digit(&self, c: u16, hex: bool, binary: bool, octal: bool) -> bool {
        if binary {
            return c == ZERO || c == ONE;
        }
        if octal {
            return (ZERO..=SEVEN).contains(&c);
        }
        if hex {
            return self.is_hex(c);
        }
        self.is_digit(c)
    }

    fn single_quote_is_string(&self) -> bool {
        matches!(
            self.language,
            CodeSyntaxLanguage::Python
                | CodeSyntaxLanguage::JavaScript
                | CodeSyntaxLanguage::TypeScript
                | CodeSyntaxLanguage::Shell
                | CodeSyntaxLanguage::Sql
                | CodeSyntaxLanguage::Yaml
                | CodeSyntaxLanguage::Toml
        )
    }

    fn backtick_is_string(&self) -> bool {
        matches!(
            self.language,
            CodeSyntaxLanguage::JavaScript
                | CodeSyntaxLanguage::TypeScript
                | CodeSyntaxLanguage::Go
                | CodeSyntaxLanguage::Shell
        )
    }

    fn char_quote_language(&self) -> bool {
        matches!(
            self.language,
            CodeSyntaxLanguage::Rust
                | CodeSyntaxLanguage::CFamily
                | CodeSyntaxLanguage::Java
                | CodeSyntaxLanguage::Kotlin
                | CodeSyntaxLanguage::Go
        )
    }
}

fn looks_like_type(word: &str) -> bool {
    let Some(first) = word.chars().next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    if word.chars().any(|c| c.is_lowercase()) {
        return true;
    }
    let letters = word.chars().all(|c| c.is_uppercase());
    let count = word.chars().count();
    letters && (2..=5).contains(&count)
}

fn is_ident_start(c: u16) -> bool {
    (UPPER_A..=UPPER_Z).contains(&c)
        || (LOWER_A..=LOWER_Z).contains(&c)
        || c == UNDERSCORE
        || (128..0xD800).contains(&c)
        || c > 0xDFFF
}

fn is_ident_cont(c: u16) -> bool {
    is_ident_start(c) || (ZERO..=NINE).contains(&c)
}

fn is_space(c: u16) -> bool {
    c == SPACE || c == TAB || c == 11 || c == 12
}
