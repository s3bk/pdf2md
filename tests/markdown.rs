//! Markdown rendering of hand-built `Flow`s: no PDF involved.

use pdf2md::{flows_to_markdown, Options, PageBreak};
use pdf_text::entry::{CellContent, Flow, Line, Run, RunType, TableRun};
use pdf_text::util::Rect;

fn word(text: &str, h: f32) -> pdf2md::Word {
    pdf2md::Word {
        text: text.to_string(),
        rect: Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h,
        },
    }
}

fn line(text: &str, h: f32) -> Line {
    Line {
        words: text.split_whitespace().map(|w| word(w, h)).collect(),
    }
}

fn run(kind: RunType, lines: &[&str], h: f32) -> Run {
    Run {
        kind,
        lines: lines.iter().map(|l| line(l, h)).collect(),
    }
}

fn flow(runs: Vec<Run>) -> Flow {
    Flow {
        lines: vec![],
        runs,
    }
}

fn md(pages: &[Flow]) -> String {
    flows_to_markdown(
        pages,
        &Options {
            page_break: PageBreak::None,
            ..Options::default()
        },
    )
}

#[test]
fn paragraphs_are_separated_and_continuations_joined() {
    let page = flow(vec![
        run(RunType::Paragraph, &["first", "paragraph"], 10.0),
        run(
            RunType::ParagraphContinuation,
            &["still", "the", "same"],
            10.0,
        ),
        run(RunType::Paragraph, &["second"], 10.0),
    ]);
    let out = md(&[page]);
    assert_eq!(out, "first paragraph still the same\n\nsecond\n");
}

#[test]
fn headings_are_sized_against_body_text() {
    let page = flow(vec![
        run(RunType::Header, &["Title"], 24.0),
        run(RunType::Header, &["Section"], 15.0),
        run(RunType::Paragraph, &["body text"], 10.0),
        run(RunType::Header, &["Small"], 10.5),
    ]);
    let out = md(&[page]);
    assert!(out.starts_with("# Title\n\n"), "{out}");
    assert!(out.contains("## Section\n\n"), "{out}");
    assert!(out.contains("### Small"), "{out}");
}

#[test]
fn headings_are_clamped_to_max_level() {
    let page = flow(vec![
        run(RunType::Paragraph, &["body"], 10.0),
        run(RunType::Header, &["Small"], 10.5),
    ]);
    let out = flows_to_markdown(
        &[page],
        &Options {
            max_heading_level: 2,
            page_break: PageBreak::None,
            ..Options::default()
        },
    );
    assert!(out.contains("## Small"), "{out}");
}

#[test]
fn tables_become_pipe_tables_with_a_header_row() {
    let cell = |text: &str| {
        Some(CellContent {
            text: text.to_string(),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
        })
    };
    let table = TableRun {
        columns: 3,
        rows: vec![
            vec![cell("name"), cell("qty"), cell("price")],
            vec![cell("bolt"), cell("4"), None],
            vec![None, None, None],
            vec![cell("nut | washer"), cell("1"), cell("0.50")],
        ],
    };
    let page = flow(vec![run(RunType::Table(table), &[], 10.0)]);
    let out = md(&[page]);
    assert_eq!(
        out,
        "| name | qty | price |\n| --- | --- | --- |\n| bolt | 4 |  |\n| nut \\| washer | 1 | 0.50 |\n"
    );
}

#[test]
fn hyphens_at_a_line_end_are_joined() {
    let page = flow(vec![run(
        RunType::Paragraph,
        &["hyphen-", "ation", "is", "one", "word"],
        10.0,
    )]);
    assert!(md(&[page]).contains("hyphenation is one word"));

    let page = flow(vec![run(RunType::Paragraph, &["well-", "known"], 10.0)]);
    let out = flows_to_markdown(
        &[page],
        &Options {
            dehyphenate: false,
            ..Options::default()
        },
    );
    assert!(out.contains("well- known"), "{out}");
}

#[test]
fn pages_are_separated() {
    let page = || flow(vec![run(RunType::Paragraph, &["text"], 10.0)]);
    let pages = [page(), page()];
    let out = flows_to_markdown(
        &pages,
        &Options {
            page_break: PageBreak::Rule,
            merge_pages: false,
            ..Options::default()
        },
    );
    assert_eq!(out, "text\n\n---\n\ntext\n");
}

#[test]
fn page_comments_are_emitted() {
    let page = flow(vec![run(RunType::Paragraph, &["text"], 10.0)]);
    let out = flows_to_markdown(
        &[page],
        &Options {
            page_comments: true,
            page_break: PageBreak::None,
            ..Options::default()
        },
    );
    assert_eq!(out, "<!-- page 1 -->\n\ntext\n");
}

// ------------------------------------------------------- across page breaks

/// A line at a given height down the page (the first word's `y` is the line's).
fn line_at(text: &str, y: f32, h: f32) -> Line {
    let mut line = line(text, h);
    for word in &mut line.words {
        word.rect.y = y;
    }
    line
}

fn run_at(kind: RunType, lines: &[(&str, f32)], h: f32) -> Run {
    Run {
        kind,
        lines: lines.iter().map(|(text, y)| line_at(text, *y, h)).collect(),
    }
}

fn para(pages: &[&str]) -> Vec<Flow> {
    pages
        .iter()
        .map(|text| flow(vec![run(RunType::Paragraph, &[text], 10.0)]))
        .collect()
}

#[test]
fn a_paragraph_cut_by_a_page_break_is_one_paragraph() {
    let pages = para(&["and then it", "continues here."]);
    assert_eq!(md(&pages), "and then it continues here.\n");
    assert!(flows_to_markdown(
        &pages,
        &Options {
            merge_pages: false,
            page_break: PageBreak::None,
            ..Options::default()
        }
    )
    .contains("and then it\n\ncontinues here."));
}

#[test]
fn a_list_item_does_not_continue_the_page_before() {
    let pages = para(&["the steps are", "1. Do this first."]);
    assert_eq!(md(&pages), "the steps are\n\n1. Do this first.\n");
}

#[test]
fn a_closed_paragraph_does_not_continue() {
    let pages = para(&["This one ends here.", "A new one begins."]);
    assert_eq!(md(&pages), "This one ends here.\n\nA new one begins.\n");
}

#[test]
fn hyphenation_across_a_page_break_is_undone() {
    let pages = para(&["the hyphen-", "ation rule applies."]);
    assert_eq!(md(&pages), "the hyphenation rule applies.\n");
}

#[test]
fn a_page_comment_marks_where_the_page_broke() {
    let pages = para(&["one long", "sentence."]);
    let out = flows_to_markdown(
        &pages,
        &Options {
            page_comments: true,
            page_break: PageBreak::None,
            ..Options::default()
        },
    );
    assert_eq!(
        out,
        "<!-- page 1 -->\n\none long <!-- page 2 --> sentence.\n"
    );
}

#[test]
fn a_table_continues_across_a_page_break() {
    let cell = |text: &str| {
        Some(CellContent {
            text: text.to_string(),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
        })
    };
    let table = |rows: &[(&str, &str)]| {
        let mut all = vec![vec![cell("name"), cell("qty")]];
        for (a, b) in rows {
            all.push(vec![cell(a), cell(b)]);
        }
        RunType::Table(TableRun {
            columns: 2,
            rows: all,
        })
    };
    let pages = [
        flow(vec![run(table(&[("bolt", "4")]), &[], 10.0)]),
        flow(vec![run(table(&[("nut", "1")]), &[], 10.0)]),
    ];
    assert_eq!(
        md(&pages),
        "| name | qty |\n| --- | --- |\n| bolt | 4 |\n| nut | 1 |\n"
    );
}

#[test]
fn a_heading_wrapped_over_two_lines_is_one_heading() {
    let page = flow(vec![
        run_at(RunType::Header, &[("A long title that wraps", 100.0)], 24.0),
        run_at(RunType::Header, &[("onto a second line", 130.0)], 24.0),
        run_at(RunType::Paragraph, &[("body text", 200.0)], 10.0),
    ]);
    assert_eq!(
        md(&[page]),
        "# A long title that wraps onto a second line\n\nbody text\n"
    );
}

#[test]
fn a_heading_cut_by_a_page_break_is_one_heading() {
    let pages = [
        flow(vec![run_at(
            RunType::Header,
            &[("The Section That", 700.0)],
            20.0,
        )]),
        flow(vec![
            run_at(RunType::Header, &[("goes on overleaf", 100.0)], 20.0),
            run_at(RunType::Paragraph, &[("body text", 130.0)], 10.0),
        ]),
    ];
    let out = md(&pages);
    assert_eq!(out, "# The Section That goes on overleaf\n\nbody text\n");
}

// ------------------------------------------------------------------ headings

#[test]
fn bold_sentences_are_not_headings() {
    let page = flow(vec![
        run(
            RunType::Header,
            &["Designed for e-book readers or double-sided printing."],
            12.0,
        ),
        run(RunType::Paragraph, &["body text"], 10.0),
    ]);
    assert_eq!(
        md(&[page]),
        "Designed for e-book readers or double-sided printing.\n\nbody text\n"
    );
}

#[test]
fn numbering_sets_the_heading_levels() {
    let page = flow(vec![
        run(RunType::Header, &["Chapter 1"], 15.0),
        run(RunType::Paragraph, &["body text"], 10.0),
        run(RunType::Header, &["1.1 Security"], 12.0),
        run(RunType::Header, &["1.1.1 Deeper Still"], 12.0),
        run(RunType::Header, &["Chapter 2"], 15.0),
        run(RunType::Header, &["2.1 Posture"], 12.0),
    ]);
    let out = md(&[page]);
    for expected in [
        "# Chapter 1",
        "## 1.1 Security",
        "### 1.1.1 Deeper Still",
        "# Chapter 2",
        "## 2.1 Posture",
    ] {
        assert!(
            out.lines().any(|line| line == expected),
            "{expected} missing in:\n{out}"
        );
    }
}

// --------------------------------------------------- running headers/footers

const RUNNING: &str = "OSSTMM 3 – The Open Source Security Testing Methodology Manual";

#[test]
fn running_headers_are_dropped() {
    let pages: Vec<Flow> = ["first body", "second body", "third body", "fourth body"]
        .iter()
        .map(|text| {
            flow(vec![
                run_at(RunType::Paragraph, &[(RUNNING, 750.0)], 9.0),
                run_at(RunType::Paragraph, &[(text, 700.0)], 10.0),
            ])
        })
        .collect();
    let out = md(&pages);
    assert!(!out.contains("Open Source Security"), "{out}");
    for text in ["first body", "second body", "third body", "fourth body"] {
        assert!(out.contains(text), "{out}");
    }
}

#[test]
fn a_footer_that_leads_with_the_page_number_is_dropped() {
    let pages: Vec<Flow> = (1..=5)
        .map(|nr| {
            let footer = format!("{nr} Official OSSTMM Certifications: www.isecom.org");
            flow(vec![
                run_at(RunType::Paragraph, &[("body text", 700.0)], 10.0),
                run_at(RunType::Paragraph, &[(footer.as_str(), 40.0)], 8.0),
            ])
        })
        .collect();
    let out = md(&pages);
    assert!(!out.contains("Official OSSTMM Certifications"), "{out}");
}

#[test]
fn a_header_read_into_a_line_keeps_the_prose_after_it() {
    let mut pages: Vec<Flow> = (1..=4)
        .map(|_| {
            flow(vec![
                run_at(RunType::Paragraph, &[(RUNNING, 750.0)], 9.0),
                run_at(RunType::Paragraph, &[("body text", 700.0)], 10.0),
            ])
        })
        .collect();
    let merged = format!("{RUNNING} the treatment of the topic continues here.");
    pages.push(flow(vec![run_at(
        RunType::Paragraph,
        &[(merged.as_str(), 700.0)],
        10.0,
    )]));
    let out = md(&pages);
    assert!(
        out.contains("the treatment of the topic continues here."),
        "{out}"
    );
    assert!(!out.contains("Open Source Security"), "{out}");
}
