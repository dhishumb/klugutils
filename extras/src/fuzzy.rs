//! A small subsequence scorer for `:jump QUERY` and for answers typed at the picker without
//! choosing a row. Every whitespace-separated word of the query must appear in the text in
//! order (not necessarily adjacent), ignoring case; runs, word starts and short gaps score
//! higher.

/// The score of `query` against `text`, or `None` when a word of the query is not a
/// subsequence of the text. An empty query matches everything with score 0.
pub fn score(query: &str, text: &str) -> Option<i64> {
    let hay: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let mut total = 0;
    for word in query.split_whitespace() {
        let needle: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
        total += word_score(&needle, &hay)?;
    }
    Some(total)
}

/// The best greedy alignment of `needle` over every start position of its first char.
fn word_score(needle: &[char], hay: &[char]) -> Option<i64> {
    let first = *needle.first()?;
    let mut best: Option<i64> = None;
    for start in (0..hay.len()).filter(|&i| hay[i] == first) {
        let Some(s) = align(needle, hay, start) else {
            // No match from here means none from any later start either.
            break;
        };
        best = Some(best.map_or(s, |b| b.max(s)));
    }
    best
}

fn align(needle: &[char], hay: &[char], start: usize) -> Option<i64> {
    let mut score = 0;
    let mut pos = start;
    let mut prev: Option<usize> = None;
    for &c in needle {
        let i = (pos..hay.len()).find(|&i| hay[i] == c)?;
        score += 1;
        if i == 0 {
            score += 10;
        } else if !hay[i - 1].is_alphanumeric() {
            score += 6;
        }
        match prev {
            Some(p) if p + 1 == i => score += 5,
            Some(p) => score -= ((i - p - 1) as i64).min(4),
            None => {}
        }
        prev = Some(i);
        pos = i + 1;
    }
    Some(score)
}

/// Indexes of the texts that match `query`, best first; equal scores keep their order.
pub fn rank<'a>(query: &str, texts: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut hits: Vec<(i64, usize)> = texts
        .into_iter()
        .enumerate()
        .filter_map(|(i, t)| score(query, t).map(|s| (s, i)))
        .collect();
    hits.sort_by_key(|&(s, i)| (std::cmp::Reverse(s), i));
    hits.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_or_nothing() {
        assert!(score("gh", "GitHub").is_some());
        assert!(score("ghb", "GitHub").is_some());
        assert!(score("hg", "GitHub").is_none());
        assert!(score("x", "GitHub").is_none());
        assert_eq!(score("", "anything"), Some(0));
        assert_eq!(score("  ", ""), Some(0));
        assert!(score("a", "").is_none());
    }

    #[test]
    fn every_word_must_match() {
        let t = "t3 Pull requests https://github.com/pulls";
        assert!(score("pull git", t).is_some());
        assert!(score("git pull", t).is_some());
        assert!(score("pull gitlab", t).is_none());
    }

    #[test]
    fn runs_and_word_starts_win() {
        // A contiguous run beats the same letters scattered.
        assert!(score("doc", "docs page").unwrap() > score("doc", "dear old cat").unwrap());
        // A word start beats the middle of a word.
        assert!(score("rpc", "the rpc doc").unwrap() > score("rpc", "xxrpcxx").unwrap());
        // The start of the text beats a later word start.
        assert!(score("er", "ermine x").unwrap() > score("er", "x ermine").unwrap());
        // Case does not matter.
        assert_eq!(score("ERM", "ermine"), score("erm", "Ermine"));
    }

    #[test]
    fn best_alignment_is_taken() {
        // Greedy from the first `e` would match e..r..m far apart (14); the later start
        // is a run at a word start (19).
        assert_eq!(score("erm", "e x x x x x ermine"), Some(19));
        assert!(score("erm", "e x x x x x ermine").unwrap() > score("erm", "exxxxrxxxxm").unwrap());
    }

    #[test]
    fn ranking() {
        let texts = [
            "Settings",
            "ermine rpc docs",
            "Example Domain",
            "ermine://start",
        ];
        assert_eq!(rank("erm", texts), vec![1, 3]);
        assert_eq!(rank("ex", texts)[0], 2);
        assert_eq!(rank("", texts), vec![0, 1, 2, 3]);
        assert!(rank("zzz", texts).is_empty());
    }
}
