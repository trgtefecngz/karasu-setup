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
        (Some(a), Some(b)) => a.cmp(b),
    }))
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
        ] {
            assert_eq!(compare(a, b), Some(want), "{a} {b}");
        }
        for bad in ["", "1.0", "1.0.0-", "1.0.x", "1.0.0-a b", "1..0", "+1.0.0", "1.0.0.0"] {
            assert!(!valid(bad), "{bad}");
        }
    }
}
