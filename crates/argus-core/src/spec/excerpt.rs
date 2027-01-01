//! Patterns in a text of which only a part is known.

use std::ops::Range;

use regex::Regex;
use regex_syntax::hir::{Dot, Hir, HirKind, Repetition};

/// A part of a text. It is whole if nothing is missing on either side.
#[derive(Debug, Clone, Copy)]
pub struct Excerpt<'a> {
    /// What is known.
    pub text: &'a str,
    /// Something is missing before it.
    pub is_cut_before: bool,
    /// Something is missing after it.
    pub is_cut_after: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

impl Excerpt<'_> {
    /// Where the pattern is found, whatever is missing. `None` can also mean that it depends on
    /// that.
    ///
    /// A pattern looks at more than it finds only where it asks for the edge of a text, a line
    /// or a word, and then at the one letter on either side. So it is certain if it doesn't ask
    /// that where the text was cut: because there is a letter in between, or because it finds
    /// something in a way in which it doesn't ask.
    #[must_use]
    pub fn find(&self, pattern: &Regex) -> Option<Range<usize>> {
        let sides = [
            (Side::Before, self.is_cut_before),
            (Side::After, self.is_cut_after),
        ];
        let cut = sides.into_iter().filter(|(_, is_cut)| *is_cut);
        let cut: Vec<Side> = cut.map(|(side, _)| side).collect();
        if cut.is_empty() {
            return Some(pattern.find(self.text)?.range());
        }
        let parsed = regex_syntax::parse(pattern.as_str()).ok()?;
        // Each of the sides can be certain in one of the two ways.
        (0..1 << cut.len()).find_map(|ways: usize| {
            let (mut before, mut after) = ("", "");
            let mut pattern = parsed.clone();
            let any = Hir::dot(Dot::AnyChar).to_string();
            for (place, side) in cut.iter().enumerate() {
                match side {
                    _ if ways >> place & 1 == 0 => pattern = without_edge(&pattern, *side),
                    Side::Before => before = &any,
                    Side::After => after = &any,
                }
            }
            let pattern = Regex::new(&format!("{before}({pattern}){after}")).ok()?;
            Some(pattern.captures(self.text)?.get(1)?.range())
        })
    }
}

/// A pattern that finds the same, apart from what asks for an edge before its first letter, or
/// after its last one.
fn without_edge(pattern: &Hir, side: Side) -> Hir {
    match pattern.kind() {
        HirKind::Empty | HirKind::Literal(_) | HirKind::Class(_) => pattern.clone(),
        HirKind::Look(_) => Hir::fail(),
        HirKind::Capture(inner) => without_edge(&inner.sub, side),
        HirKind::Repetition(often) => Hir::repetition(Repetition {
            min: often.min,
            max: often.max,
            greedy: often.greedy,
            sub: Box::new(without_edge(&often.sub, side)),
        }),
        HirKind::Alternation(ways) => {
            Hir::alternation(ways.iter().map(|way| without_edge(way, side)).collect())
        }
        HirKind::Concat(parts) => {
            let mut is_first = true;
            let mut each = |part: &Hir| {
                let part_of_it = if is_first {
                    without_edge(part, side)
                } else {
                    part.clone()
                };
                // After something that can be nothing, the next one can still be the first.
                is_first &= part.properties().minimum_len() == Some(0);
                part_of_it
            };
            let parts = if side == Side::Before {
                parts.iter().map(each).collect()
            } else {
                let mut parts: Vec<Hir> = parts.iter().rev().map(&mut each).collect();
                parts.reverse();
                parts
            };
            Hir::concat(parts)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // a broken fixture should stop the test
mod tests {
    use super::*;

    /// Compare with what could be there.
    #[test]
    fn what_is_found_is_there_whatever_is_missing() {
        let patterns = [
            "a",
            "^a",
            "a$",
            r"\ba",
            r"a\b",
            r"\Ba",
            r"a\B",
            "(?m)^a",
            "(?m)a$",
            "(?R)(?m)a$",
            "a|^b",
            "^b|a",
            "a*$",
            "^a*",
            "^",
            "$",
            r"\b",
            "(^|x)a",
            "a(x|$)",
            r"(\ba)+",
            r"(a\b)+",
            r"a$|a[xé \n\r]",
            "[x \n]",
            r"a(?-u:\B)|a\b$|(?-u:\B)\b$",
            r"(?i)A\b|B$",
            "a?b?$",
            r"x?\bab?",
            "(a|b)*$",
            r"(?-u:\b)a",
            r"a(?-u:\b)",
            "(?x) a $ # end",
            "^(a|b)+$",
            "aa",
            r"\b{start}a",
            r"a\b{end-half}",
            "é?a",
            ".",
            "(?s).$",
            "",
        ];
        let texts = [
            "", "a", "b", "ab", "ba", "aa", "a b", "éa", "aé", "a\n", "\na", "x a", "b\r\na",
        ];
        let missing = ["", "a", "b", "x", "é", " ", "\n", "\r", "a\n", "\r\n", "xx"];
        let mut found = 0;
        for pattern in patterns {
            let pattern = Regex::new(pattern).unwrap();
            for text in texts {
                for (is_cut_before, is_cut_after) in [(true, false), (false, true), (true, true)] {
                    let excerpt = Excerpt {
                        text,
                        is_cut_before,
                        is_cut_after,
                    };
                    let Some(range) = excerpt.find(&pattern) else {
                        continue;
                    };
                    found += 1;
                    assert!(text.get(range).is_some());
                    for before in missing
                        .iter()
                        .filter(|text| is_cut_before || text.is_empty())
                    {
                        for after in missing
                            .iter()
                            .filter(|text| is_cut_after || text.is_empty())
                        {
                            let whole = [before, text, after].concat();
                            assert!(
                                pattern.is_match(&whole),
                                "{pattern} in {whole:?} with {excerpt:?}"
                            );
                        }
                    }
                }
            }
        }
        assert!(found > 400, "{found}");
    }

    #[test]
    fn what_needs_no_edge_is_found_at_one() {
        for (pattern, text, before, after) in [
            ("Saved", "Saved", true, true),
            (r"Saved\b", "Saved it", true, true),
            (r"^x|Saved", "Saved", true, false),
            (r"bre\w+", "a brea", false, true),
            ("(?m)^bread$", "a\nbread\n", true, false),
        ] {
            let excerpt = Excerpt {
                text,
                is_cut_before: before,
                is_cut_after: after,
            };
            let found = excerpt.find(&Regex::new(pattern).unwrap());
            assert!(found.is_some_and(|found| found.len() >= 4), "{pattern}");
        }
    }
}
