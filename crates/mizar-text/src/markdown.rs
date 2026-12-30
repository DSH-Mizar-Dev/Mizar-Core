//! Block parser behind the conversation screen.
//!
//! Ported from iOS 1.0.4 `MarkdownBlocks.swift`. Nothing here fails: an
//! unterminated fence is a reply still arriving, and everything else that
//! matches no block is a paragraph.

/// How one table column lines up, from the separator row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarkdownTableAlignment {
    Leading,
    Center,
    Trailing,
}

/// A GFM table: a header row, body rows, and one alignment per column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownTable {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub alignments: Vec<MarkdownTableAlignment>,
}

impl MarkdownTable {
    /// Alignment of one column. Out-of-range columns lead, matching Swift.
    pub fn alignment_at(&self, column: isize) -> MarkdownTableAlignment {
        if column < 0 {
            return MarkdownTableAlignment::Leading;
        }
        self.alignments
            .get(column as usize)
            .copied()
            .unwrap_or(MarkdownTableAlignment::Leading)
    }
}

/// One item of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownListItem {
    /// What to draw in front: `•` for a bullet, `1.` for an ordered item.
    pub marker: String,
    /// Leading spaces in the source, for nesting. A tab counts as one.
    pub indent: usize,
    /// The item's text, without its marker.
    pub text: String,
}

/// One block of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownBlock {
    /// Prose. Lines are joined with `\n`.
    Paragraph(String),
    /// A heading. Level is the number of `#` characters (1..=6).
    Heading { level: u8, text: String },
    /// Consecutive list items.
    List(Vec<MarkdownListItem>),
    /// A block quote, its lines joined with `\n`.
    Quote(String),
    /// A fenced code block. An unterminated fence runs to the end of the text.
    Code {
        language: Option<String>,
        text: String,
    },
    /// A GFM table.
    Table(MarkdownTable),
    /// A horizontal rule.
    Divider,
    /// An image the model wrote on its own line.
    Image { alt: Option<String>, path: String },
}

/// One image reference, as written. The title is dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageReference {
    pub alt: Option<String>,
    pub destination: String,
}

/// Namespace for the block parser, matching the Swift caseless enum.
pub struct MarkdownBlocks;

impl MarkdownBlocks {
    /// Cut a message into the blocks it draws. Never empty for non-empty input
    /// that contains a non-blank line.
    pub fn parse(source: &str) -> Vec<MarkdownBlock> {
        let normalized = normalize_newlines(source);
        let lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
        let mut blocks = Vec::new();
        let mut index = 0usize;

        while index < lines.len() {
            let raw = lines[index].clone();
            let trimmed = trim_ws(&raw);

            if trimmed.is_empty() {
                index += 1;
                continue;
            }

            if let Some(info) = trimmed.strip_prefix("```") {
                let language = trim_ws(info);
                let mut body = Vec::new();
                index += 1;
                while index < lines.len() {
                    if trim_ws(&lines[index]).starts_with("```") {
                        index += 1;
                        break;
                    }
                    body.push(lines[index].clone());
                    index += 1;
                }
                blocks.push(MarkdownBlock::Code {
                    language: if language.is_empty() {
                        None
                    } else {
                        Some(language)
                    },
                    text: body.join("\n"),
                });
                continue;
            }

            if let Some((table, next)) = table_at(index, &lines) {
                blocks.push(MarkdownBlock::Table(table));
                index = next;
                continue;
            }

            if let Some((level, text)) = heading(&trimmed) {
                blocks.push(MarkdownBlock::Heading { level, text });
                index += 1;
                continue;
            }

            if is_divider(&trimmed) {
                blocks.push(MarkdownBlock::Divider);
                index += 1;
                continue;
            }

            if trimmed.starts_with('>') {
                let mut quoted = Vec::new();
                while index < lines.len() {
                    let candidate = trim_ws(&lines[index]);
                    if !candidate.starts_with('>') {
                        break;
                    }
                    let mut text = candidate[1..].to_string();
                    if text.starts_with(' ') {
                        text.remove(0);
                    }
                    quoted.push(text);
                    index += 1;
                }
                blocks.push(MarkdownBlock::Quote(quoted.join("\n")));
                continue;
            }

            if let Some(first) = list_item(&raw) {
                let mut items = vec![first];
                index += 1;
                while index < lines.len() {
                    let Some(next) = list_item(&lines[index]) else {
                        break;
                    };
                    items.push(next);
                    index += 1;
                }
                blocks.push(MarkdownBlock::List(items));
                continue;
            }

            let mut paragraph = Vec::new();
            while index < lines.len() {
                let text = trim_ws(&lines[index]);
                if text.is_empty() || starts_block(index, &lines) {
                    break;
                }
                paragraph.push(text);
                index += 1;
            }
            if paragraph.is_empty() {
                paragraph.push(trimmed);
                index += 1;
            }
            if let Some(pictures) = Self::images_in(&paragraph) {
                blocks.extend(pictures);
            } else {
                blocks.push(MarkdownBlock::Paragraph(paragraph.join("\n")));
            }
        }

        blocks
    }

    /// Read one image reference off the front of a string.
    ///
    /// The length is a Swift `Character` count (Unicode scalar count for the
    /// strings this parser sees).
    pub fn image_reference(source: &str) -> Option<(ImageReference, usize)> {
        let characters: Vec<char> = source.chars().collect();
        if characters.len() <= 4 || characters[0] != '!' || characters[1] != '[' {
            return None;
        }

        let mut depth = 0isize;
        let mut close = -1isize;
        let mut cursor = 1isize;
        while (cursor as usize) < characters.len() {
            let character = characters[cursor as usize];
            if character == '\\' {
                cursor += 2;
                continue;
            }
            if character == '[' {
                depth += 1;
            }
            if character == ']' {
                depth -= 1;
                if depth == 0 {
                    close = cursor;
                    break;
                }
            }
            cursor += 1;
        }
        if close <= 0
            || (close as usize) + 1 >= characters.len()
            || characters[(close as usize) + 1] != '('
        {
            return None;
        }

        let mut alt: String = characters[2..close as usize].iter().collect();
        alt = trim_ws(&alt);
        alt = alt.replace("\\]", "]").replace("\\[", "[");
        let alt = if alt.is_empty() { None } else { Some(alt) };

        let mut parens = 0isize;
        let mut end = -1isize;
        cursor = close + 1;
        while (cursor as usize) < characters.len() {
            let character = characters[cursor as usize];
            if character == '\\' {
                cursor += 2;
                continue;
            }
            if character == '(' {
                parens += 1;
            }
            if character == ')' {
                parens -= 1;
                if parens == 0 {
                    end = cursor;
                    break;
                }
            }
            cursor += 1;
        }
        if end <= close + 2 {
            return None;
        }

        let mut inside: String = characters[(close as usize) + 2..end as usize]
            .iter()
            .collect();
        inside = trim_ws(&inside);
        if let Some(rest) = inside.strip_prefix('<') {
            if let Some(angle) = rest.find('>') {
                inside = rest[..angle].to_string();
            }
        } else if let Some(space) = inside.find([' ', '\t']) {
            if let Some(rel) = inside[space..].find(['"', '\'']) {
                let quote = space + rel;
                if space < quote {
                    inside.truncate(space);
                }
            }
        }
        inside = trim_ws(&inside);
        if inside.is_empty() {
            return None;
        }

        Some((
            ImageReference {
                alt,
                destination: inside,
            },
            end as usize + 1,
        ))
    }

    /// Every image reference a paragraph is made of, when it is made of nothing else.
    pub fn images_in(lines: &[String]) -> Option<Vec<MarkdownBlock>> {
        let mut found = Vec::new();
        for line in lines {
            let mut rest = line.as_str();
            let mut placed = false;
            loop {
                rest = rest.trim_start_matches([' ', '\t']);
                if rest.is_empty() {
                    break;
                }
                let Some((reference, length)) = Self::image_reference(rest) else {
                    break;
                };
                found.push(MarkdownBlock::Image {
                    alt: reference.alt,
                    path: reference.destination,
                });
                placed = true;
                rest = match rest.char_indices().nth(length) {
                    Some((byte, _)) => &rest[byte..],
                    None => "",
                };
            }
            if !placed || !trim_ws(rest).is_empty() {
                return None;
            }
        }
        if found.is_empty() {
            None
        } else {
            Some(found)
        }
    }
}

fn starts_block(index: usize, lines: &[String]) -> bool {
    let trimmed = trim_ws(&lines[index]);
    if trimmed.is_empty() || trimmed.starts_with("```") {
        return true;
    }
    if heading(&trimmed).is_some() || is_divider(&trimmed) {
        return true;
    }
    if trimmed.starts_with('>') {
        return true;
    }
    if list_item(&lines[index]).is_some() {
        return true;
    }
    table_at(index, lines).is_some()
}

fn heading(line: &str) -> Option<(u8, String)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.starts_with(' ') {
        return None;
    }
    let text = trim_ws(rest);
    if text.is_empty() {
        return None;
    }
    Some((hashes as u8, text))
}

fn is_divider(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| *c != ' ').collect();
    let mut chars = compact.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if compact.chars().count() < 3 {
        return false;
    }
    matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
}

fn list_item(line: &str) -> Option<MarkdownListItem> {
    let mut indent = 0usize;
    let mut body = line;
    while body.starts_with(' ') || body.starts_with('\t') {
        indent += 1;
        body = &body[body.chars().next().unwrap_or(' ').len_utf8()..];
    }

    if body.starts_with("- ") || body.starts_with("* ") || body.starts_with("+ ") {
        let text = trim_ws(&body[2..]);
        if text.is_empty() {
            return None;
        }
        return Some(MarkdownListItem {
            marker: "•".to_string(),
            indent,
            text,
        });
    }

    let mut digit_bytes = 0usize;
    let mut digit_chars = 0usize;
    for ch in body.chars() {
        if !ch.is_numeric() {
            break;
        }
        digit_chars += 1;
        digit_bytes += ch.len_utf8();
    }
    if !(1..=3).contains(&digit_chars) {
        return None;
    }
    let rest = &body[digit_bytes..];
    if !(rest.starts_with(". ") || rest.starts_with(") ")) {
        return None;
    }
    let text = trim_ws(&rest[2..]);
    if text.is_empty() {
        return None;
    }
    Some(MarkdownListItem {
        marker: format!("{}.", &body[..digit_bytes]),
        indent,
        text,
    })
}

fn table_at(index: usize, lines: &[String]) -> Option<(MarkdownTable, usize)> {
    if index + 1 >= lines.len() {
        return None;
    }
    let header_line = &lines[index];
    if !header_line.contains('|') {
        return None;
    }
    let alignments = separator_alignments(&lines[index + 1])?;
    let header = cells(header_line);
    if header.is_empty() {
        return None;
    }

    let mut rows = Vec::new();
    let mut cursor = index + 2;
    while cursor < lines.len() {
        let candidate = &lines[cursor];
        let trimmed = trim_ws(candidate);
        if trimmed.is_empty() || !candidate.contains('|') {
            break;
        }
        let mut row = cells(candidate);
        if row.len() < header.len() {
            row.extend(std::iter::repeat_n(String::new(), header.len() - row.len()));
        } else if row.len() > header.len() {
            row.truncate(header.len());
        }
        rows.push(row);
        cursor += 1;
    }

    Some((
        MarkdownTable {
            header,
            rows,
            alignments,
        },
        cursor,
    ))
}

fn separator_alignments(line: &str) -> Option<Vec<MarkdownTableAlignment>> {
    let trimmed = trim_ws(line);
    if !trimmed.contains('|') {
        return None;
    }
    let raw = cells(&trimmed);
    if raw.is_empty() {
        return None;
    }
    let mut alignments = Vec::with_capacity(raw.len());
    for cell in raw {
        let text = trim_ws(&cell);
        if !text.contains('-') {
            return None;
        }
        let dashes: String = text.trim_matches(':').to_string();
        if dashes.is_empty() || !dashes.chars().all(|c| c == '-') {
            return None;
        }
        let leading = text.starts_with(':');
        let trailing = text.ends_with(':');
        if leading && trailing {
            alignments.push(MarkdownTableAlignment::Center);
        } else if trailing {
            alignments.push(MarkdownTableAlignment::Trailing);
        } else {
            alignments.push(MarkdownTableAlignment::Leading);
        }
    }
    Some(alignments)
}

fn cells(line: &str) -> Vec<String> {
    let mut body = trim_ws(line);
    if body.starts_with('|') {
        body.remove(0);
    }
    if body.ends_with('|') {
        body.pop();
    }
    body.split('|').map(trim_ws).collect()
}

fn normalize_newlines(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// `CharacterSet.whitespaces`: Unicode Zs plus tab. Newlines are not included.
fn is_line_whitespace(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

fn trim_ws(s: &str) -> String {
    s.trim_matches(is_line_whitespace).to_string()
}
