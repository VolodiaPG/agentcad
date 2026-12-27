//! `difflib.get_close_matches` with its defaults: at most 3 words with a ratio of 0.6 or more.

fn longest(a: &[char], b: &[char], popular: &[char], alo: usize, ahi: usize, blo: usize, bhi: usize) -> (usize, usize, usize) {
    let (mut besti, mut bestj, mut size) = (alo, blo, 0);
    let mut previous = vec![0usize; b.len() + 1];
    let mut i = alo;
    while i < ahi {
        let mut row = vec![0usize; b.len() + 1];
        let mut j = blo;
        while j < bhi {
            if b[j] == a[i] && !popular.contains(&b[j]) {
                let k = previous[j] + 1;
                row[j + 1] = k;
                if k > size { besti = i + 1 - k; bestj = j + 1 - k; size = k; }
            }
            j += 1;
        }
        previous = row;
        i += 1;
    }
    while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] { besti -= 1; bestj -= 1; size += 1; }
    while besti + size < ahi && bestj + size < bhi && a[besti + size] == b[bestj + size] { size += 1; }
    (besti, bestj, size)
}

fn matched(a: &[char], b: &[char], popular: &[char]) -> usize {
    let mut total = 0;
    let mut queue = vec![(0, a.len(), 0, b.len())];
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(a, b, popular, alo, ahi, blo, bhi);
        if k == 0 { continue; }
        total += k;
        if alo < i && blo < j { queue.push((alo, i, blo, j)); }
        if i + k < ahi && j + k < bhi { queue.push((i + k, ahi, j + k, bhi)); }
    }
    total
}

pub fn close_matches(word: &str, possibilities: &[String]) -> Vec<String> {
    let b: Vec<char> = word.chars().collect();
    // SequenceMatcher's "popular" characters, for words of 200 or more.
    let mut popular: Vec<char> = Vec::new();
    if b.len() >= 200 {
        for c in &b {
            if !popular.contains(c) && b.iter().filter(|x| *x == c).count() > b.len() / 100 + 1 { popular.push(*c); }
        }
    }
    let mut scored: Vec<(f64, String)> = Vec::new();
    for x in possibilities {
        let a: Vec<char> = x.chars().collect();
        let length = a.len() + b.len();
        // A word this long can't reach the cutoff; this also bounds the work.
        if length > 0 && (2.0 * (a.len().min(b.len()) as f64) / (length as f64)) < 0.6 { continue; }
        let ratio = if length == 0 { 1.0 } else { 2.0 * (matched(&a, &b, &popular) as f64) / (length as f64) };
        if ratio >= 0.6 { scored.push((ratio, x.clone())); }
    }
    scored.sort_by(|l, r| r.0.partial_cmp(&l.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| r.1.as_bytes().cmp(l.1.as_bytes())));
    scored.into_iter().take(3).map(|(_, x)| x).collect()
}
