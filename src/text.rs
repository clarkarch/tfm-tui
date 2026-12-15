//! Shared text measurement helpers: greedy word wrap and ellipsis.
//!
//! Both take a `measure` callback so the caller decides whether a width is a
//! character count or the terminal's native cell width.

/// Truncates one line to a cell budget, ending with an ellipsis.
#[must_use]
pub fn ellipsize(text: &str, budget: usize, measure: &dyn Fn(&str) -> u32) -> String {
    if budget == 0 {
        return String::new();
    }
    let room = u32::try_from(budget.saturating_sub(1)).unwrap_or(u32::MAX);
    let mut kept = String::new();
    for character in text.chars() {
        let mut candidate = kept.clone();
        candidate.push(character);
        if measure(&candidate) > room {
            break;
        }
        kept = candidate;
    }
    kept.push('…');
    kept
}

/// Greedy word wrap with hard cuts for space-less runs.
#[must_use]
pub fn wrap(text: &str, budget: usize, measure: &dyn Fn(&str) -> u32) -> Vec<String> {
    if budget == 0 {
        return Vec::new();
    }
    let max = u32::try_from(budget).unwrap_or(u32::MAX);
    let mut chunks: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let mut rest = String::new();
        for character in word.chars() {
            let mut candidate = rest.clone();
            candidate.push(character);
            if !rest.is_empty() && measure(&candidate) > max {
                chunks.push(std::mem::take(&mut rest));
                rest.push(character);
            } else {
                rest = candidate;
            }
        }
        if !rest.is_empty() {
            chunks.push(rest);
        }
    }
    if chunks.is_empty() {
        return vec![String::new()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for chunk in chunks {
        let next = if current.is_empty() { chunk.clone() } else { format!("{current} {chunk}") };
        if current.is_empty() || measure(&next) <= max {
            current = next;
        } else {
            lines.push(std::mem::take(&mut current));
            current = chunk;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{ellipsize, wrap};

    fn width(text: &str) -> u32 {
        u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
    }

    #[test]
    fn wrap_counts_the_rows_a_panel_reserves() {
        let lines = wrap("the quick brown fox jumps over the lazy dog", 12, &width);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| width(line) <= 12), "{lines:?}");
        assert_eq!(lines.join(" "), "the quick brown fox jumps over the lazy dog");
    }

    #[test]
    fn a_spaceless_run_is_cut_hard() {
        let lines = wrap("abcdefghij", 4, &width);
        assert_eq!(lines, vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn ellipsize_stays_inside_the_budget() {
        let text = ellipsize("abcdefghij", 5, &width);
        assert_eq!(text, "abcd…");
        assert!(width(&text) <= 5);
    }
}
