//! Texts that are damaged, very long or very deep.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use sokkel_markdown::{Kind, Node, Options, TooDeep, parse, parse_with};

fn all() -> Options {
    Options {
        math: true,
        frontmatter: true,
        ..Options::default()
    }
}

/// Fails if a place is not at the boundary of a character, is outside the place of its parent, or
/// comes before the node before it.
fn check_places(text: &str, node: &Node) {
    assert!(text.get(node.place.range()).is_some(), "{text:?} {node:?}");
    for point in [node.place.start, node.place.end] {
        let before = &text[..point.offset];
        let from = before.rfind(['\n', '\r']).map_or(0, |at| at + 1);
        if !before.ends_with('\r') {
            assert_eq!(point.column, point.offset - from + 1, "{text:?} {node:?}");
        }
    }
    let mut last = node.place.start.offset;
    for child in &node.children {
        let range = child.place.range();
        assert!(last <= range.start, "{text:?} {child:?} in {node:?}");
        assert!(range.end <= node.place.end.offset, "{text:?} {child:?}");
        last = range.start;
        check_places(text, child);
    }
}

#[test]
fn a_text_can_end_at_each_byte() {
    let text = "---\na: 1\n---\n# A *b* #\n\n> - [x] `c` ~~d~~\n>\n>   ```rust x\n>   e\n\n\
        | a | b\\|c |\n|:-:|---|\n| \u{e9} | www.e.org |\n\n[^n]: me@e.org\n\t> f\n\n\
        ![g *h*](<i j> \"k\") [l][m] &amp;&#35;\\*  \n<b c='d'>\r\n\r\n[m]: /n\n  'o'\n\n\
        $$ p\nq\n$$\n$r$\n<div>\n\n1. s\n\n   t\n2. \u{201c}u\u{201d}\n===\n";
    for at in (0..=text.len()).filter(|at| text.is_char_boundary(*at)) {
        for part in [&text[..at], &text[at..]] {
            check_places(part, &parse_with(part, &all()).unwrap());
        }
    }
}

#[test]
fn random_texts_have_correct_places() {
    for line in include_str!("data/random.jsonl").lines() {
        let case: serde_json::Value = serde_json::from_str(line).unwrap();
        let text = case["text"].as_str().unwrap();
        check_places(text, &parse_with(text, &all()).unwrap());
    }
}

/// A reader whose time grows with the square of the length needs minutes for these texts.
#[test]
fn the_time_grows_with_the_length() {
    const LENGTH: usize = 100_000;
    let parts = [
        "\\[\n",
        "*a* ",
        "*a **a ",
        "**a *a** ",
        "a~b_c*d ~a~~ _",
        "[a",
        "[a](b) ",
        "[a](<b",
        "[a](b \"",
        "![a",
        "[^a]",
        "[a][",
        "]",
        "`a ``b ",
        "$a $",
        "<!-- a ",
        "<a b=\"",
        "<? ",
        "&a&b;",
        "http://a.b;;))&a;",
        "www.",
        "a_",
        "a_b@c ",
        "- a\n",
        "- a\n\n\tb\n",
        "> a\n",
        "words\n",
        "[a]: /u\n",
        "[a]: /u\n\n",
        "[a]: \"\n=\n",
        "| x | y |\n",
        "$$\na\n$$\n\n",
        "```\n",
        "#",
        "<div>\n\n",
        "1. a\n",
        "\t",
        "\\",
        "\r",
    ];
    let check = |part: &str| {
        for (start, end) in [
            ("", ""),
            ("| a | b |\n|---|---|\n", ""),
            ("[a]: /u\n[^a]: n\n\n", "@a.b"),
        ] {
            let text = format!("{start}{}{end}", part.repeat(LENGTH / part.len()));
            let before = Instant::now();
            let _ = parse_with(&text, &all());
            let time = before.elapsed();
            assert!(time < Duration::from_secs(5), "{part:?}: {time:?}");
        }
    };
    // Four threads, so that the test is fast and the computer stays free for others.
    std::thread::scope(|scope| {
        for group in parts.chunks(parts.len().div_ceil(4)) {
            scope.spawn(move || group.iter().copied().for_each(check));
        }
    });
}

#[test]
fn a_deep_text_gives_an_error_on_a_small_stack() {
    let read = || {
        let deep = |start: &str, end: &str| {
            parse(&format!("{}a{}", start.repeat(50_000), end.repeat(50_000)))
        };
        assert_eq!(deep(">", ""), Err(TooDeep));
        assert_eq!(deep("- ", ""), Err(TooDeep));
        assert_eq!(deep("*a _b ", " b_ a*"), Err(TooDeep));
        assert_eq!(deep("![", "](b)"), Err(TooDeep));
        // Emphasis can be in a cell, a list and a quote.
        let cell = format!(
            "> - | {}b{} |\n>   |---|\n",
            "*a ".repeat(500),
            " a*".repeat(500)
        );
        assert_eq!(parse(&cell), Err(TooDeep));
        // A tree of the maximum depth: the root, the quotes, the paragraph and the words.
        let tree = parse(&format!("{}a", ">".repeat(197))).unwrap();
        assert_eq!(tree.plain_text(), "a");
        assert_eq!(parse(&format!("{}a", ">".repeat(198))), Err(TooDeep));
    };
    let thread = std::thread::Builder::new().stack_size(512 * 1024);
    thread.spawn(read).unwrap().join().unwrap();
}

#[test]
fn a_link_is_never_in_a_link() {
    let tree = parse("[a http://e.org [b](c)](d) [www.e.org *me@e.org*](f)\n").unwrap();
    let mut urls = Vec::new();
    tree.each(&mut |node| {
        if let Kind::Link { url, .. } = &node.kind {
            urls.push(url.clone());
        }
    });
    assert_eq!(urls, ["http://e.org", "c", "f"]);
}

#[test]
fn the_properties_are_only_at_the_top() {
    let kind = |text: &str| parse_with(text, &all()).unwrap().children[0].kind.clone();
    assert!(matches!(kind("+++\na = 1\n+++"), Kind::Frontmatter { value, .. } if value == "a = 1"));
    assert!(matches!(kind("---\r\n---\r\nb"), Kind::Frontmatter { value, .. } if value.is_empty()));
    assert_eq!(kind("---\na: 1\n"), Kind::ThematicBreak);
    assert_eq!(kind("\n---\na: 1\n---\n"), Kind::ThematicBreak);
    let tree = parse_with("---\na: 1\n---\n\nb\n", &all()).unwrap();
    assert_eq!(tree.children[1].place.start.line, 5);
}

#[test]
fn a_byte_order_mark_and_a_zero_byte() {
    let tree = parse("\u{feff}# a\0b").unwrap();
    assert_eq!(tree.children[0].kind, Kind::Heading { depth: 1 });
    assert_eq!(tree.plain_text(), "a\u{fffd}b");
    assert_eq!(tree.children[0].place.start.offset, 3);
}
