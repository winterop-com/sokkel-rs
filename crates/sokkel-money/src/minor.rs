//! Arithmetic on bare minor units, for code that works in `i64` and adds
//! the currency back itself. [`Money`](crate::Money) has the same
//! operations as methods.

use std::fmt;

/// Basis points in the whole: 10 000 basis points are 100 %.
///
/// ```
/// use sokkel_money::{WHOLE_BP, share_bp};
///
/// assert_eq!(share_bp(1_234, WHOLE_BP), 1_234);
/// ```
pub const WHOLE_BP: i64 = 10_000;

/// `amount` rounded to the nearest multiple of `step` (half away from
/// zero). A step of 1 or less leaves it as it is. It saturates at the ends
/// of `i64`, and does not overflow.
///
/// ```
/// use sokkel_money::round_to;
///
/// assert_eq!(round_to(12_949, 100), 12_900);
/// assert_eq!(round_to(12_950, 100), 13_000);
/// assert_eq!(round_to(-150, 100), -200);
/// assert_eq!(round_to(7, 1), 7);
/// ```
pub fn round_to(amount: i64, step: i64) -> i64 {
    if step <= 1 {
        return amount;
    }
    let (amount, step) = (i128::from(amount), i128::from(step));
    let half = step / 2;
    let rounded = if amount >= 0 {
        (amount + half) / step * step
    } else {
        -((-amount + half) / step * step)
    };
    saturate(rounded)
}

/// `amount` times `basis_points` / 10 000, rounded half away from zero. A
/// quarter is 2 500 basis points. It saturates at the ends of `i64`.
///
/// If you round each share on its own, the shares do not always add back
/// up to the whole. For example, three thirds of 100 are 33 + 33 + 33. To
/// divide an amount, use [`allocate`].
///
/// ```
/// use sokkel_money::share_bp;
///
/// assert_eq!(share_bp(10_000, 2_500), 2_500);
/// assert_eq!(share_bp(333, 5_000), 167);
/// assert_eq!(share_bp(-333, 5_000), -167);
/// ```
pub fn share_bp(amount: i64, basis_points: i64) -> i64 {
    let p = i128::from(amount) * i128::from(basis_points);
    let whole = i128::from(WHOLE_BP);
    let q = if p >= 0 {
        (p + whole / 2) / whole
    } else {
        (p - whole / 2) / whole
    };
    saturate(q)
}

/// The weights given to [`allocate`] add up to zero, or there are none.
/// Thus there is nothing to divide by.
///
/// ```
/// use sokkel_money::{NoWeights, allocate};
///
/// assert_eq!(allocate(100, &[0, 0]), Err(NoWeights));
/// assert_eq!(NoWeights.to_string(), "the weights to divide by add up to zero");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoWeights;

impl fmt::Display for NoWeights {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the weights to divide by add up to zero")
    }
}

impl std::error::Error for NoWeights {}

/// `amount` divided in proportion to `weights`, in whole minor units that
/// always add back up to `amount`.
///
/// Each part is first its exact share rounded toward zero. The units left
/// over are fewer than the parts. They go one each to the parts that lost
/// the most to that rounding, the earlier part first on a tie (the largest
/// remainder method). A part with weight 0 gets nothing.
///
/// For a negative amount, the size is divided and each part is negated.
/// Thus the parts are the negatives of the parts of the positive amount.
///
/// ```
/// use sokkel_money::allocate;
///
/// // Three equal parts of 100: the earlier part takes the unit left over.
/// assert_eq!(allocate(100, &[1, 1, 1]), Ok(vec![34, 33, 33]));
/// // 70 % and 30 % of 1 001: 700.7 and 300.3, the unit to the larger remainder.
/// assert_eq!(allocate(1_001, &[7_000, 3_000]), Ok(vec![701, 300]));
/// assert_eq!(allocate(-100, &[1, 1, 1]), Ok(vec![-34, -33, -33]));
/// ```
pub fn allocate(amount: i64, weights: &[u64]) -> Result<Vec<i64>, NoWeights> {
    let total: u128 = weights.iter().map(|&w| u128::from(w)).sum();
    if total == 0 {
        return Err(NoWeights);
    }
    let size = u128::from(amount.unsigned_abs());
    // size < 2^64 and each weight < 2^64, so a product fits in u128.
    let mut parts: Vec<u128> = Vec::with_capacity(weights.len());
    let mut remainders: Vec<(u128, usize)> = Vec::with_capacity(weights.len());
    for (i, &w) in weights.iter().enumerate() {
        let exact = size * u128::from(w);
        parts.push(exact / total);
        remainders.push((exact % total, i));
    }
    let given: u128 = parts.iter().sum();
    let left = usize::try_from(size - given).unwrap_or(usize::MAX);
    // Largest remainder first; on a tie, the earlier part.
    remainders.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for &(_, i) in remainders.iter().take(left) {
        if let Some(part) = parts.get_mut(i) {
            *part += 1;
        }
    }
    let sign: i128 = if amount < 0 { -1 } else { 1 };
    Ok(parts
        .into_iter()
        // A part is at most `size`, at most 2^63: it fits in i128.
        .map(|p| saturate(i128::try_from(p).unwrap_or(i128::MAX) * sign))
        .collect())
}

/// `value` clamped to `i64`.
fn saturate(value: i128) -> i64 {
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}
