//! The rules for `*`, `_` and `~`: which runs open and close emphasis, and which two go together.

use unicode_general_category::{GeneralCategory as Category, get_general_category};

/// What a character is, for the rules of emphasis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// White space, or the start or the end of the words.
    Space,
    Punctuation,
    Word,
}

pub(crate) fn class(c: Option<char>) -> Class {
    let Some(c) = c.filter(|c| !c.is_whitespace()) else {
        return Class::Space;
    };
    let punctuation = if c.is_ascii() {
        c.is_ascii_punctuation()
    } else {
        matches!(
            get_general_category(c),
            Category::ConnectorPunctuation
                | Category::DashPunctuation
                | Category::OpenPunctuation
                | Category::ClosePunctuation
                | Category::InitialPunctuation
                | Category::FinalPunctuation
                | Category::OtherPunctuation
                | Category::MathSymbol
                | Category::CurrencySymbol
                | Category::ModifierSymbol
                | Category::OtherSymbol
        )
    };
    if punctuation {
        Class::Punctuation
    } else {
        Class::Word
    }
}

/// No run, or no entry.
pub(crate) const NONE: usize = usize::MAX;

/// A run of `*`, `_` or `~` that can open or close emphasis.
#[derive(Debug)]
pub(crate) struct Run {
    /// Its entry in the words.
    pub entry: usize,
    pub mark: u8,
    /// The number of marks that nothing used yet, and the number in the text.
    pub length: usize,
    written: usize,
    opens: bool,
    closes: bool,
    previous: usize,
    next: usize,
}

/// The groups of runs for which a failed search for an opening run has the same result.
const GROUPS: usize = 15;

/// The runs that can still open or close emphasis, in the sequence of the text.
#[derive(Debug)]
pub(crate) struct Runs {
    all: Vec<Run>,
    /// The last run.
    pub last: usize,
}

impl Runs {
    pub fn new() -> Self {
        Runs {
            all: Vec::new(),
            last: NONE,
        }
    }

    /// Adds a run with the characters before and after it.
    pub fn add(
        &mut self,
        entry: usize,
        mark: u8,
        length: usize,
        before: Option<char>,
        after: Option<char>,
    ) {
        let (before, after) = (class(before), class(after));
        let left = after == Class::Word || after == Class::Punctuation && before != Class::Word;
        let right = before == Class::Word || before == Class::Punctuation && after != Class::Word;
        let (opens, closes) = if mark == b'_' {
            (
                left && (!right || before == Class::Punctuation),
                right && (!left || after == Class::Punctuation),
            )
        } else {
            (left, right)
        };
        let id = self.all.len();
        if let Some(last) = self.all.get_mut(self.last) {
            last.next = id;
        }
        self.all.push(Run {
            entry,
            mark,
            length,
            written: length,
            opens,
            closes,
            previous: self.last,
            next: NONE,
        });
        self.last = id;
    }

    fn remove(&mut self, id: usize) {
        let (previous, next) = (self.all[id].previous, self.all[id].next);
        if let Some(run) = self.all.get_mut(previous) {
            run.next = next;
        }
        if let Some(run) = self.all.get_mut(next) {
            run.previous = previous;
        } else {
            self.last = previous;
        }
    }

    /// Removes all runs after `bottom`.
    pub fn clear_after(&mut self, bottom: usize) {
        while self.last != NONE && self.last != bottom {
            self.remove(self.last);
        }
    }

    /// True if `open` and `close` are the two ends of emphasis.
    fn fits(&self, open: usize, close: usize) -> bool {
        let (open, close) = (&self.all[open], &self.all[close]);
        if open.mark != close.mark || !open.opens {
            return false;
        }
        if open.mark == b'~' {
            return open.written == close.written;
        }
        let two_ways = open.closes || close.opens;
        let thirds = open.written.is_multiple_of(3) && close.written.is_multiple_of(3);
        !two_ways || thirds || !(open.written + close.written).is_multiple_of(3)
    }

    /// Finds each emphasis after the run `bottom`. Calls `join` with the entries of its opening and
    /// its closing run, its mark and its number of marks, and then removes the runs.
    pub fn resolve(&mut self, bottom: usize, join: &mut dyn FnMut(&Run, &Run, usize)) {
        let first = if bottom == NONE { 0 } else { bottom + 1 };
        // The first run that a search for an opening run must look at, for each group.
        let mut from = [first; GROUPS];
        let mut close = self.last;
        if close == NONE || close == bottom {
            return;
        }
        while self.all[close].previous != bottom && self.all[close].previous != NONE {
            close = self.all[close].previous;
        }
        while close != NONE {
            let run = &self.all[close];
            if !run.closes {
                close = run.next;
                continue;
            }
            let group = match run.mark {
                b'~' => 12 + run.written.min(2),
                mark => {
                    run.written % 3 + 3 * usize::from(run.opens) + 6 * usize::from(mark == b'_')
                }
            };
            let mut open = run.previous;
            while open != NONE && open >= from[group] && !self.fits(open, close) {
                open = self.all[open].previous;
            }
            if open == NONE || open < from[group] {
                from[group] = close;
                let next = self.all[close].next;
                if !self.all[close].opens {
                    self.remove(close);
                }
                close = next;
                continue;
            }
            let least = self.all[open].length.min(self.all[close].length);
            let count = if self.all[close].mark == b'~' {
                least
            } else {
                least.min(2)
            };
            while self.all[close].previous != open {
                self.remove(self.all[close].previous);
            }
            self.all[open].length -= count;
            self.all[close].length -= count;
            join(&self.all[open], &self.all[close], count);
            if self.all[open].length == 0 {
                self.remove(open);
            }
            if self.all[close].length == 0 {
                let next = self.all[close].next;
                self.remove(close);
                close = next;
            }
        }
        self.clear_after(bottom);
    }
}
