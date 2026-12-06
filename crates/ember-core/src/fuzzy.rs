//! Fuzzy matching for the command palette and quick open.
//!
//! A query matches if its characters appear in order in the candidate
//! (case-insensitive). The score rewards consecutive runs, matches at word
//! boundaries and matches in the last path segment, and penalises gaps.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i64,
    /// Char indices into the candidate that matched, for highlighting.
    pub positions: Vec<usize>,
}

fn is_boundary(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => matches!(p, '/' | '\\' | '_' | '-' | '.' | ' ' | ':') || (p.is_lowercase() && c.is_uppercase()),
    }
}

/// Scores `candidate` against `query`; `None` if it doesn't match.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<Match> {
    let query: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    if query.is_empty() {
        return Some(Match { score: 0, positions: Vec::new() });
    }
    let chars: Vec<char> = candidate.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let last_sep = chars.iter().rposition(|c| *c == '/' || *c == '\\').map_or(0, |i| i + 1);

    // Greedy forward pass to check the match exists, then a backward pass that
    // tightens the match to the right-most compact window.
    let mut qi = 0;
    let mut end = 0;
    for (i, c) in lower.iter().enumerate() {
        if qi < query.len() && *c == query[qi] {
            qi += 1;
            end = i;
        }
    }
    if qi < query.len() {
        return None;
    }
    let mut positions = vec![0; query.len()];
    let mut qi = query.len();
    let mut i = end + 1;
    while qi > 0 {
        i -= 1;
        if lower[i] == query[qi - 1] {
            qi -= 1;
            positions[qi] = i;
        }
    }
    // Prefer boundary positions: for each matched char, if an equal char at a
    // word boundary exists between the previous and next match, move there.
    for k in 0..positions.len() {
        let lo = if k == 0 { 0 } else { positions[k - 1] + 1 };
        let hi = if k + 1 < positions.len() { positions[k + 1] } else { chars.len() };
        if !is_boundary(positions[k].checked_sub(1).map(|p| chars[p]), chars[positions[k]])
            && let Some(b) =
                (lo..hi).find(|&j| lower[j] == query[k] && is_boundary(j.checked_sub(1).map(|p| chars[p]), chars[j]))
        {
            // Only move if it keeps the following match order valid.
            if k + 1 == positions.len() || b < positions[k + 1] {
                positions[k] = b;
            }
        }
    }

    let mut score: i64 = 0;
    for (k, &p) in positions.iter().enumerate() {
        score += 10;
        if p >= last_sep {
            score += 10;
        }
        let gap = if k > 0 { Some(p - positions[k - 1] - 1) } else { None };
        match gap {
            // Continuing a run beats starting a new word.
            Some(0) => score += 30,
            _ => {
                if is_boundary(p.checked_sub(1).map(|i| chars[i]), chars[p]) {
                    score += 25;
                }
                if let Some(g) = gap {
                    score -= (g as i64).min(20);
                }
            }
        }
    }
    if positions.first() == Some(&last_sep) {
        score += 15;
    }
    score -= (chars.len() as i64) / 8;
    Some(Match { score, positions })
}

/// Filters and sorts `candidates` by score (best first, stable for ties).
pub fn rank<'a, T>(query: &str, candidates: &'a [T], key: impl Fn(&T) -> &str) -> Vec<(&'a T, Match)> {
    let mut out: Vec<(&T, Match)> =
        candidates.iter().filter_map(|c| fuzzy_match(query, key(c)).map(|m| (c, m))).collect();
    out.sort_by_key(|(_, m)| std::cmp::Reverse(m.score));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_required() {
        assert!(fuzzy_match("abc", "a_b_c").is_some());
        assert!(fuzzy_match("abd", "a_b_c").is_none());
        assert!(fuzzy_match("", "anything").is_some());
    }

    #[test]
    fn case_insensitive_with_positions() {
        let m = fuzzy_match("OF", "Open File").unwrap();
        assert_eq!(m.positions, vec![0, 5]);
    }

    #[test]
    fn filename_beats_directory_match() {
        let files = ["src/editor/mod.rs", "crates/main/lib.rs", "src/main.rs"];
        let ranked = rank("main", &files, |s| s);
        assert_eq!(*ranked[0].0, "src/main.rs");
    }

    #[test]
    fn word_boundaries_preferred() {
        let cmds = ["Toggle Sidebar", "Go to Symbol", "Format Selection"];
        let ranked = rank("ts", &cmds, |s| s);
        assert_eq!(*ranked[0].0, "Toggle Sidebar");
    }

    #[test]
    fn consecutive_beats_scattered() {
        let a = fuzzy_match("edit", "editor.rs").unwrap();
        let b = fuzzy_match("edit", "e_d_i_t.rs").unwrap();
        assert!(a.score > b.score);
    }
}
