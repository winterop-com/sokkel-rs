//! Compares the trees with those of remark, for the texts in `tests/data`.

#![allow(clippy::unwrap_used)]

use serde_json::{Map, Value, json};
use sokkel_markdown::{Align, Kind, Node, Options, ReferenceKind, parse_with};

/// The node in the form of `tests/data/make.mjs`.
fn plain(node: &Node, with_places: bool) -> Value {
    let reference = |kind: &ReferenceKind| match kind {
        ReferenceKind::Shortcut => "shortcut",
        ReferenceKind::Collapsed => "collapsed",
        ReferenceKind::Full => "full",
    };
    let fields = match &node.kind {
        Kind::Heading { depth } => json!({ "depth": depth }),
        Kind::List { start, spread } => {
            json!({ "ordered": start.is_some(), "start": start, "spread": spread })
        }
        Kind::ListItem { checked, spread } => json!({ "checked": checked, "spread": spread }),
        Kind::Code { lang, meta, value } => json!({ "lang": lang, "meta": meta, "value": value }),
        Kind::Math { meta, value } => json!({ "meta": meta, "value": value }),
        Kind::Definition {
            label,
            identifier,
            url,
            title,
        } => json!({ "label": label, "identifier": identifier, "url": url, "title": title }),
        Kind::FootnoteDefinition { label, identifier }
        | Kind::FootnoteReference { label, identifier } => {
            json!({ "label": label, "identifier": identifier })
        }
        Kind::Table { align } => {
            let align: Vec<Option<&str>> = align
                .iter()
                .map(|align| match align {
                    Align::None => None,
                    Align::Left => Some("left"),
                    Align::Center => Some("center"),
                    Align::Right => Some("right"),
                })
                .collect();
            json!({ "align": align })
        }
        Kind::Link { url, title } => json!({ "url": url, "title": title }),
        Kind::Image { alt, url, title } => json!({ "alt": alt, "url": url, "title": title }),
        Kind::LinkReference {
            label,
            identifier,
            reference: kind,
        } => {
            json!({ "label": label, "identifier": identifier, "referenceType": reference(kind) })
        }
        Kind::ImageReference {
            alt,
            label,
            identifier,
            reference: kind,
        } => json!({
            "alt": alt, "label": label, "identifier": identifier, "referenceType": reference(kind)
        }),
        kind => match kind.value() {
            Some(value) => json!({ "value": value }),
            None => json!({}),
        },
    };
    let mut out: Map<String, Value> = fields.as_object().unwrap().clone();
    out.insert("type".into(), node.kind.name().into());
    if with_places {
        out.insert(
            "at".into(),
            json!([node.place.start.offset, node.place.end.offset]),
        );
    }
    let children = node.children.iter().map(|child| plain(child, with_places));
    out.insert("children".into(), children.collect());
    Value::Object(out)
}

/// The tree of remark with `children` in each node, and with or without the places.
fn expected(tree: &Value, with_places: bool) -> Value {
    let mut out = tree.as_object().unwrap().clone();
    if !with_places {
        out.remove("at");
    }
    let children = tree["children"].as_array().into_iter().flatten();
    let children = children.map(|child| expected(child, with_places)).collect();
    out.insert("children".into(), children);
    Value::Object(out)
}

/// True if remark gives a place to each node. It has none for some bare addresses.
fn has_places(tree: &Value) -> bool {
    !tree["at"].is_null()
        && tree["children"]
            .as_array()
            .into_iter()
            .flatten()
            .all(has_places)
}

/// The names of the texts with a different tree, and those with the same tree but other places.
fn differences(data: &str, options: &Options) -> (Vec<String>, Vec<String>) {
    let (mut trees, mut places) = (Vec::new(), Vec::new());
    for line in data.lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let (name, text) = (&case["name"], case["text"].as_str().unwrap());
        let tree = parse_with(text, options).unwrap();
        let name = name.as_str().unwrap().to_owned();
        if plain(&tree, false) != expected(&case["tree"], false) {
            trees.push(name);
        } else if text.is_ascii()
            && has_places(&case["tree"])
            && plain(&tree, true) != expected(&case["tree"], true)
        {
            places.push(name);
        }
    }
    (trees, places)
}

#[test]
fn commonmark() {
    let data = include_str!("data/commonmark.jsonl");
    assert_eq!(data.lines().count(), 652);
    let (trees, places) = differences(data, &Options::default());
    // remark finds an address in `<foo\+@bar.example.com>`, which CommonMark gives as words.
    assert_eq!(trees, ["606 Autolinks"]);
    // The place starts or ends at other white space: a divided tab, or the last line end of code
    // with no closing fence.
    let different = [
        "5 Tabs",
        "6 Tabs",
        "7 Tabs",
        "117 Indented code blocks",
        "126 Fenced code blocks",
        "127 Fenced code blocks",
        "137 Fenced code blocks",
        "139 Fenced code blocks",
        "193 Link reference definitions",
        "215 Link reference definitions",
        "237 Block quotes",
        "260 List items",
    ];
    assert_eq!(places, different);
}

#[test]
fn random_texts() {
    let data = include_str!("data/random.jsonl");
    assert_eq!(data.lines().count(), 1000);
    let options = Options {
        math: true,
        ..Options::default()
    };
    let (trees, places) = differences(data, &options);
    let numbers = |names: Vec<String>| -> Vec<u32> {
        names
            .iter()
            .filter_map(|name| name.strip_prefix("random ")?.parse().ok())
            .collect()
    };
    // remark does not start a list in a quote or a list after some blocks, where CommonMark does:
    // 113, 210 and 796. It counts the marks that remain of a run, and CommonMark counts all marks
    // of the run: 521. All others are bare addresses next to other marks.
    let different = [2, 113, 210, 464, 481, 515, 521, 784, 796, 857, 867, 884];
    assert_eq!(numbers(trees), different);
    // Here also, the difference is at white space.
    let different = [445, 530, 561, 626, 727, 765, 815, 871, 986];
    assert_eq!(numbers(places), different);
}
