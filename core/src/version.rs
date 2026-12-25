//! `26.12.3`, or `26.12.3-trial` for something before it.

use std::cmp::Ordering;

type Parsed<'a> = (Vec<u32>, Option<&'a str>);

fn parse(s: &str) -> Option<Parsed<'_>> {
    let (numbers, tail) = match s.split_once('-') {
        Some((n, t)) => (n, Some(t)),
        None => (s, None),
    };
    let numbers: Option<Vec<u32>> = numbers
        .split('.')
        .map(|n| n.bytes().all(|b| b.is_ascii_digit()).then(|| n.parse().ok()).flatten())
        .collect();
    let numbers = numbers.filter(|n| n.len() == 3)?;
    let good = |t: &str| {
        !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    };
    tail.is_none_or(good).then_some((numbers, tail))
}

pub fn valid(s: &str) -> bool {
    s.len() <= 40 && parse(s).is_some()
}

/// `None` when one of them is not a version.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    let ((a, at), (b, bt)) = (parse(a)?, parse(b)?);
    Some(a.cmp(&b).then_with(|| match (at, bt) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => tails(a, b),
    }))
}

/// `trial9` before `trial10`: digits count as a number, everything else as text.
fn tails(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a, b);
    loop {
        let ((p, r), (q, s)) = (first(x), first(y));
        let number = |t: &str| t.starts_with(|c: char| c.is_ascii_digit());
        let order = if number(p) && number(q) {
            // However long: without the noughts in front the longer one is larger.
            let (p, q) = (p.trim_start_matches('0'), q.trim_start_matches('0'));
            p.len().cmp(&q.len()).then_with(|| p.cmp(q))
        } else {
            p.cmp(q)
        };
        if order.is_ne() || (r.is_empty() && s.is_empty()) {
            // Two texts that differ are never the same version: `trial1` and `trial01`.
            return order.then_with(|| a.cmp(b));
        }
        (x, y) = (r, s);
    }
}

/// The digits, or everything up to the next digit, and the rest.
fn first(s: &str) -> (&str, &str) {
    let digit = s.starts_with(|c: char| c.is_ascii_digit());
    s.split_at(s.find(|c: char| c.is_ascii_digit() != digit).unwrap_or(s.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order() {
        for (a, b, want) in [
            ("26.12.10", "26.12.9", Ordering::Greater),
            ("26.12.3-trial", "26.12.3", Ordering::Less),
            ("26.12.3-trial", "26.12.2", Ordering::Greater),
            ("1.0.0", "1.0.0", Ordering::Equal),
            ("26.12.4-trial2", "26.12.4-trial", Ordering::Greater),
            ("26.12.4-trial10", "26.12.4-trial9", Ordering::Greater),
            ("26.12.4-trial10", "26.12.4", Ordering::Less),
            ("1.0.0-rc.2", "1.0.0-rc.10", Ordering::Less),
            ("1.0.0-trial2a", "1.0.0-trial2", Ordering::Greater),
            ("1.0.0-trial01", "1.0.0-trial1", Ordering::Less),
            ("1.0.0-9", "1.0.0-a", Ordering::Less),
            ("1.0.0-trial99999999999999999999", "1.0.0-trial100000000000000000000", Ordering::Less),
        ] {
            assert_eq!(compare(a, b), Some(want), "{a} {b}");
            assert_eq!(compare(b, a), Some(want.reverse()), "{b} {a}");
        }
        for bad in ["", "1.0", "1.0.0-", "1.0.x", "1.0.0-a b", "1..0", "+1.0.0", "1.0.0.0"] {
            assert!(!valid(bad), "{bad}");
        }
    }
}
