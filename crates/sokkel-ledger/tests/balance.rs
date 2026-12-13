//! The balancing rule over many random entries: every entry that is made
//! sums to zero in each currency, every set of postings that does not is
//! refused, and a reversal undoes its entry exactly.
//!
//! Plain loops over a small seeded generator, so a failure repeats.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use sokkel_ledger::{Entry, EntryError, Posting, check_balanced};
use sokkel_money::{Currency, Money};

/// xorshift64*: enough randomness for tests, with no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A non-zero amount, mostly small, sometimes near the ends of `i64`.
    fn amount(&mut self) -> i64 {
        let magnitude = match self.below(10) {
            0 => i64::MAX - i64::try_from(self.below(1_000)).unwrap(),
            1..=3 => i64::try_from(self.below(1 << 40)).unwrap() + 1,
            _ => i64::try_from(self.below(100_000)).unwrap() + 1,
        };
        if self.below(2) == 0 {
            magnitude
        } else {
            -magnitude
        }
    }
}

fn currencies() -> Vec<Currency> {
    ["EUR", "USD", "JPY", "KWD"]
        .iter()
        .map(|c| Currency::parse(c).unwrap())
        .collect()
}

/// Random balanced postings: in one to three currencies, a few lines
/// each, the last of each currency's lines making up its sum. Lines are
/// split where needed so none is zero or past `i64`.
fn balanced(rng: &mut Rng) -> Vec<Posting<u8>> {
    let all = currencies();
    let mut postings = Vec::new();
    let count = 1 + rng.below(3);
    for currency in all.iter().take(usize::try_from(count).unwrap()) {
        let mut sum: i128 = 0;
        for _ in 0..=rng.below(5) {
            let minor = rng.amount();
            sum += i128::from(minor);
            postings.push(Posting::new(
                u8::try_from(rng.below(8)).unwrap(),
                Money::new(minor, *currency),
            ));
        }
        // Balance the currency with lines of at most i64::MAX each.
        let mut rest = -sum;
        while rest != 0 {
            let part = rest.clamp(-i128::from(i64::MAX), i128::from(i64::MAX));
            postings.push(Posting::new(
                u8::try_from(rng.below(8)).unwrap(),
                Money::new(i64::try_from(part).unwrap(), *currency),
            ));
            rest -= part;
        }
    }
    // Shuffle, so currencies interleave.
    for i in (1..postings.len()).rev() {
        let j = usize::try_from(rng.below(u64::try_from(i + 1).unwrap())).unwrap();
        postings.swap(i, j);
    }
    postings
}

fn sums(postings: &[Posting<u8>]) -> BTreeMap<Currency, i128> {
    let mut sums = BTreeMap::new();
    for p in postings {
        *sums.entry(p.amount.currency).or_default() += i128::from(p.amount.minor);
    }
    sums
}

#[test]
fn random_balanced_entries_are_made_and_sum_to_zero_per_currency() {
    let mut rng = Rng(0x5EED_1234_ABCD_0001);
    for _ in 0..5_000 {
        let postings = balanced(&mut rng);
        let entry = Entry::new("test", postings.clone())
            .unwrap_or_else(|e| panic!("refused balanced postings ({e}): {postings:?}"));
        assert_eq!(entry.postings(), postings.as_slice(), "kept as given");
        for (currency, sum) in sums(entry.postings()) {
            assert_eq!(sum, 0, "{currency} does not sum to zero");
        }
    }
}

#[test]
fn random_unbalanced_postings_are_refused() {
    let mut rng = Rng(0x5EED_1234_ABCD_0002);
    for _ in 0..5_000 {
        let mut postings = balanced(&mut rng);
        // Put a line out by a non-zero amount that keeps it a valid,
        // non-zero amount.
        let i = usize::try_from(rng.below(u64::try_from(postings.len()).unwrap())).unwrap();
        let minor = postings[i].amount.minor;
        let off = 1 + i64::try_from(rng.below(1_000)).unwrap();
        let changed = if minor > 0 { minor - off } else { minor + off };
        let changed = if changed == 0 { minor * 2 } else { changed };
        postings[i].amount = Money::new(changed, postings[i].amount.currency);
        let currency = postings[i].amount.currency;
        let sum = sums(&postings)[&currency];
        assert_ne!(sum, 0);
        assert_eq!(
            Entry::new("test", postings.clone()),
            Err(EntryError::Unbalanced { currency, sum }),
            "{postings:?}"
        );
    }
}

#[test]
fn a_posting_of_nothing_is_refused_even_when_the_rest_balance() {
    let mut rng = Rng(0x5EED_1234_ABCD_0003);
    for _ in 0..1_000 {
        let mut postings = balanced(&mut rng);
        let i = usize::try_from(rng.below(u64::try_from(postings.len() + 1).unwrap())).unwrap();
        let currency = postings[0].amount.currency;
        postings.insert(i, Posting::new(0, Money::zero(currency)));
        assert_eq!(
            check_balanced(&postings),
            Err(EntryError::ZeroPosting { line: i + 1 })
        );
    }
    assert_eq!(
        Entry::<u8, &str>::new("test", []),
        Err(EntryError::NoPostings)
    );
}

#[test]
fn a_reversal_balances_and_cancels_its_entry_on_every_account() {
    let mut rng = Rng(0x5EED_1234_ABCD_0004);
    for _ in 0..2_000 {
        let entry = Entry::new("sale", balanced(&mut rng)).unwrap();
        let undo = entry.reversal("refund");
        check_balanced(undo.postings()).unwrap();
        let mut net: BTreeMap<(u8, Currency), i128> = BTreeMap::new();
        for p in entry.postings().iter().chain(undo.postings()) {
            *net.entry((p.account, p.amount.currency)).or_default() += i128::from(p.amount.minor);
        }
        assert!(net.values().all(|n| *n == 0), "{net:?}");
    }
}
