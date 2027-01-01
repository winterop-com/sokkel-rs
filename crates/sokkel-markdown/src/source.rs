//! Where the words of a block are in the text, and the lines of the text.

use crate::node::{Node, Point};

/// The words of a block, from its lines. The marks of a quote or the indent of a list are not in
/// them, so the words have parts from different places in the text.
#[derive(Debug, Default, Clone)]
pub(crate) struct Content {
    pub text: String,
    /// The start of each part: in `text`, and in the full text.
    parts: Vec<(usize, usize)>,
}

impl Content {
    /// Adds words that start at the byte `at` of the full text.
    pub fn push(&mut self, words: &str, at: usize) {
        if words.is_empty() {
            return;
        }
        let here = self.text.len();
        let continues = self
            .parts
            .last()
            .is_some_and(|(from, source)| source + (here - from) == at);
        if !continues {
            self.parts.push((here, at));
        }
        self.text.push_str(words);
    }

    /// The byte in the full text of the byte `at` of the words.
    pub fn start(&self, at: usize) -> usize {
        let next = self.parts.partition_point(|(from, _)| *from <= at);
        let Some((from, source)) = next.checked_sub(1).and_then(|i| self.parts.get(i)) else {
            return self.parts.first().map_or(0, |(_, source)| *source);
        };
        let place = source + (at - from);
        // The spaces of a divided tab are more than the bytes that they come from.
        self.parts
            .get(next)
            .map_or(place, |(_, source)| place.min(*source))
    }

    /// The byte in the full text after the words that end before `at`.
    pub fn end(&self, at: usize) -> usize {
        at.checked_sub(1)
            .map_or_else(|| self.start(0), |last| self.start(last) + 1)
    }

    /// Removes the first `length` bytes.
    pub fn cut(&mut self, length: usize) {
        if length == 0 {
            return;
        }
        let source = self.start(length);
        self.text.drain(..length);
        self.parts.retain(|(from, _)| *from > length);
        for (from, _) in &mut self.parts {
            *from -= length;
        }
        self.parts.insert(0, (0, source));
    }
}

/// The byte where each line starts.
pub(crate) struct Lines(pub Vec<usize>);

impl Lines {
    fn point(&self, offset: usize) -> Point {
        let line = self.0.partition_point(|start| *start <= offset).max(1);
        let start = self.0.get(line - 1).copied().unwrap_or(0);
        Point {
            line,
            column: offset - start + 1,
            offset,
        }
    }

    /// Adds the line and the column to each place of the tree.
    pub fn complete(&self, node: &mut Node) {
        node.place.start = self.point(node.place.start.offset);
        node.place.end = self.point(node.place.end.offset);
        for child in &mut node.children {
            self.complete(child);
        }
    }
}
