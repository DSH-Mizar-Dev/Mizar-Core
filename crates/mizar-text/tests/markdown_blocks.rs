//! Ports of `MizarKitTests/MarkdownBlocksTests.swift`.

use mizar_text::{
    ImageReference, MarkdownBlock, MarkdownBlocks, MarkdownListItem, MarkdownTable,
    MarkdownTableAlignment,
};

fn item(marker: &str, indent: usize, text: &str) -> MarkdownListItem {
    MarkdownListItem {
        marker: marker.to_string(),
        indent,
        text: text.to_string(),
    }
}

#[test]
fn paragraph_keeps_lines() {
    assert_eq!(
        MarkdownBlocks::parse("第一行\n第二行"),
        vec![MarkdownBlock::Paragraph("第一行\n第二行".into())]
    );
}

#[test]
fn blank_line_splits_paragraphs() {
    assert_eq!(
        MarkdownBlocks::parse("第一段\n\n第二段"),
        vec![
            MarkdownBlock::Paragraph("第一段".into()),
            MarkdownBlock::Paragraph("第二段".into()),
        ]
    );
}

#[test]
fn crlf_is_normalised() {
    assert_eq!(
        MarkdownBlocks::parse("一\r\n二"),
        vec![MarkdownBlock::Paragraph("一\n二".into())]
    );
}

#[test]
fn headings() {
    assert_eq!(
        MarkdownBlocks::parse("# 标题"),
        vec![MarkdownBlock::Heading {
            level: 1,
            text: "标题".into(),
        }]
    );
    assert_eq!(
        MarkdownBlocks::parse("### 三级"),
        vec![MarkdownBlock::Heading {
            level: 3,
            text: "三级".into(),
        }]
    );
}

#[test]
fn heading_at_the_start() {
    assert_eq!(
        MarkdownBlocks::parse("# 结论"),
        vec![MarkdownBlock::Heading {
            level: 1,
            text: "结论".into(),
        }]
    );
}

#[test]
fn bullet_list() {
    assert_eq!(
        MarkdownBlocks::parse("- 一\n- 二"),
        vec![MarkdownBlock::List(vec![
            item("•", 0, "一"),
            item("•", 0, "二"),
        ])]
    );
}

#[test]
fn ordered_list() {
    assert_eq!(
        MarkdownBlocks::parse("1. 一\n2. 二"),
        vec![MarkdownBlock::List(vec![
            item("1.", 0, "一"),
            item("2.", 0, "二"),
        ])]
    );
}

#[test]
fn nested_list() {
    let blocks = MarkdownBlocks::parse("- 一\n  - 一点一");
    let MarkdownBlock::List(items) = &blocks[0] else {
        panic!("expected a list, got {blocks:?}");
    };
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].indent, 2);
    assert_eq!(items[1].text, "一点一");
}

#[test]
fn quote() {
    assert_eq!(
        MarkdownBlocks::parse("> 引用一\n> 引用二\n正文"),
        vec![
            MarkdownBlock::Quote("引用一\n引用二".into()),
            MarkdownBlock::Paragraph("正文".into()),
        ]
    );
}

#[test]
fn fenced_code() {
    let source = "```swift\nlet x = 1\n\nprint(x)\n```\n后文";
    assert_eq!(
        MarkdownBlocks::parse(source),
        vec![
            MarkdownBlock::Code {
                language: Some("swift".into()),
                text: "let x = 1\n\nprint(x)".into(),
            },
            MarkdownBlock::Paragraph("后文".into()),
        ]
    );
}

#[test]
fn unterminated_fence() {
    assert_eq!(
        MarkdownBlocks::parse("```\n还在来"),
        vec![MarkdownBlock::Code {
            language: None,
            text: "还在来".into(),
        }]
    );
}

#[test]
fn table() {
    let source = "\
| 名称 | 状态 | 备注 |
|:--|:-:|--:|
| A | 运行 | 无 |
| B | 停止 | 有 |";
    let blocks = MarkdownBlocks::parse(source);
    assert_eq!(blocks.len(), 1);
    let MarkdownBlock::Table(table) = &blocks[0] else {
        panic!("expected one table, got {blocks:?}");
    };
    assert_eq!(table.header, ["名称", "状态", "备注"]);
    assert_eq!(
        table.rows,
        vec![
            vec!["A".to_string(), "运行".into(), "无".into()],
            vec!["B".to_string(), "停止".into(), "有".into()],
        ]
    );
    assert_eq!(
        table.alignments,
        vec![
            MarkdownTableAlignment::Leading,
            MarkdownTableAlignment::Center,
            MarkdownTableAlignment::Trailing,
        ]
    );
    assert_eq!(table.alignment_at(1), MarkdownTableAlignment::Center);
    assert_eq!(table.alignment_at(9), MarkdownTableAlignment::Leading);
    assert_eq!(table.alignment_at(-1), MarkdownTableAlignment::Leading);
}

#[test]
fn short_row() {
    let source = "\
| a | b | c |
|---|---|---|
| 1 | 2 |";
    let MarkdownBlock::Table(table) = &MarkdownBlocks::parse(source)[0] else {
        panic!("expected a table");
    };
    assert_eq!(
        table.rows,
        vec![vec!["1".to_string(), "2".into(), "".into()]]
    );
}

#[test]
fn pipes_without_separator() {
    let source = "a | b 是两种可能\n下一行";
    assert_eq!(
        MarkdownBlocks::parse(source),
        vec![MarkdownBlock::Paragraph(source.into())]
    );
}

#[test]
fn divider() {
    assert_eq!(MarkdownBlocks::parse("---"), vec![MarkdownBlock::Divider]);
    assert_eq!(MarkdownBlocks::parse("***"), vec![MarkdownBlock::Divider]);
}

#[test]
fn plain_text() {
    let text = "就是一句话";
    assert_eq!(
        MarkdownBlocks::parse(text),
        vec![MarkdownBlock::Paragraph(text.into())]
    );
}

#[test]
fn block_marker_ends_paragraph() {
    assert_eq!(
        MarkdownBlocks::parse("说明:\n- 一\n- 二"),
        vec![
            MarkdownBlock::Paragraph("说明:".into()),
            MarkdownBlock::List(vec![item("•", 0, "一"), item("•", 0, "二")]),
        ]
    );
}

#[test]
fn standalone_image() {
    assert_eq!(
        MarkdownBlocks::parse("![实时活动浅/深与灵动岛](docs/evidence/shot.png)"),
        vec![MarkdownBlock::Image {
            alt: Some("实时活动浅/深与灵动岛".into()),
            path: "docs/evidence/shot.png".into(),
        }]
    );
}

#[test]
fn image_without_alt() {
    assert_eq!(
        MarkdownBlocks::parse("![](docs/a.png)"),
        vec![MarkdownBlock::Image {
            alt: None,
            path: "docs/a.png".into(),
        }]
    );
}

#[test]
fn image_run() {
    assert_eq!(
        MarkdownBlocks::parse("![一](a.png)\n![二](b.jpg)"),
        vec![
            MarkdownBlock::Image {
                alt: Some("一".into()),
                path: "a.png".into(),
            },
            MarkdownBlock::Image {
                alt: Some("二".into()),
                path: "b.jpg".into(),
            },
        ]
    );
}

#[test]
fn two_images_on_one_line() {
    assert_eq!(
        MarkdownBlocks::parse("![](a.png) ![](b.png)"),
        vec![
            MarkdownBlock::Image {
                alt: None,
                path: "a.png".into(),
            },
            MarkdownBlock::Image {
                alt: None,
                path: "b.png".into(),
            },
        ]
    );
}

#[test]
fn image_destination_forms() {
    assert_eq!(
        MarkdownBlocks::parse("![图](<docs/some shot.png>)"),
        vec![MarkdownBlock::Image {
            alt: Some("图".into()),
            path: "docs/some shot.png".into(),
        }]
    );
    assert_eq!(
        MarkdownBlocks::parse("![图](docs/shot.png \"the shot\")"),
        vec![MarkdownBlock::Image {
            alt: Some("图".into()),
            path: "docs/shot.png".into(),
        }]
    );
}

#[test]
fn inline_image_stays_text() {
    let source = "见下图 ![图](a.png) 里面的按钮";
    assert_eq!(
        MarkdownBlocks::parse(source),
        vec![MarkdownBlock::Paragraph(source.into())]
    );
}

#[test]
fn image_with_caption_line() {
    let source = "![图](a.png)\n这是说明";
    assert_eq!(
        MarkdownBlocks::parse(source),
        vec![MarkdownBlock::Paragraph(source.into())]
    );
}

#[test]
fn image_between_paragraphs() {
    assert_eq!(
        MarkdownBlocks::parse("前文\n\n![图](a.png)\n\n后文"),
        vec![
            MarkdownBlock::Paragraph("前文".into()),
            MarkdownBlock::Image {
                alt: Some("图".into()),
                path: "a.png".into(),
            },
            MarkdownBlock::Paragraph("后文".into()),
        ]
    );
}

#[test]
fn image_reference_at() {
    let parsed = MarkdownBlocks::image_reference("![奖杯](a/b.png) 尾巴").expect("reference");
    assert_eq!(
        parsed.0,
        ImageReference {
            alt: Some("奖杯".into()),
            destination: "a/b.png".into(),
        }
    );
    assert_eq!(parsed.1, 14);
    assert!(MarkdownBlocks::image_reference("不是图片").is_none());
    assert!(MarkdownBlocks::image_reference("![空]()").is_none());
}

#[test]
fn table_type_is_constructible() {
    let table = MarkdownTable {
        header: vec!["a".into()],
        rows: vec![],
        alignments: vec![MarkdownTableAlignment::Leading],
    };
    assert_eq!(table.alignment_at(0), MarkdownTableAlignment::Leading);
}
