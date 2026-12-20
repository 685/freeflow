// Bound each change by the common prefix and suffix. Multiple distant
// edits from one writer are a single range, so overlaps fail closed.
pub fn change<'a>(base: &str, next: &'a str) -> (usize, usize, &'a str) {
    let shared = |a: &str, b: &str, reverse: bool| {
        if reverse {
            a.chars()
                .rev()
                .zip(b.chars().rev())
                .take_while(|(a, b)| a == b)
                .map(|(ch, _)| ch.len_utf8())
                .sum::<usize>()
        } else {
            a.chars()
                .zip(b.chars())
                .take_while(|(a, b)| a == b)
                .map(|(ch, _)| ch.len_utf8())
                .sum::<usize>()
        }
    };
    let start = shared(base, next, false);
    let suffix = shared(&base[start..], &next[start..], true);
    (
        start,
        base.len() - suffix,
        &next[start..next.len() - suffix],
    )
}
pub fn merge(base: &str, local: &str, remote: &str) -> Option<String> {
    if local == base || local == remote {
        return Some(remote.to_owned());
    }
    if remote == base {
        return Some(local.to_owned());
    }
    let mut a = change(base, local);
    let mut b = change(base, remote);
    if b.0 < a.0 {
        std::mem::swap(&mut a, &mut b)
    }
    if a.1 > b.0 || a.0 == b.0 {
        return None;
    }
    let mut result = base.to_owned();
    result.replace_range(b.0..b.1, b.2);
    result.replace_range(a.0..a.1, a.2);
    Some(result)
}

#[test]
fn rebase_unicode_and_reject_overlap() {
    assert_eq!(
        merge("🦊\n二", "🦊\n三", "🚀\n二").as_deref(),
        Some("🚀\n三")
    );
    assert_eq!(merge("abc", "axc", "ayc"), None);
    assert_eq!(merge("ab", "a⚡b", "a!b"), None);
    assert_eq!(merge("abc", "ab", "_abc").as_deref(), Some("_ab"));
}
