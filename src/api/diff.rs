//! What differs between two answers: a unified patch, which the editor shows
//! side by side.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Same,
    Del,
    Add,
}

/// The lines of the first text that went, the lines of the second that came
/// (the common beginning and end are taken out first, and a middle too
/// big for the table is shown as wholly changed).
fn script<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(Op, &'a str)> {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    let mut out: Vec<(Op, &str)> = a[..start].iter().map(|l| (Op::Same, *l)).collect();
    if ma.len().saturating_mul(mb.len()) > 4_000_000 {
        out.extend(ma.iter().map(|l| (Op::Del, *l)));
        out.extend(mb.iter().map(|l| (Op::Add, *l)));
    } else {
        // The longest common subsequence of the middles.
        let (n, m) = (ma.len(), mb.len());
        let mut table = vec![0u32; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                table[at(i, j)] = if ma[i] == mb[j] {
                    table[at(i + 1, j + 1)] + 1
                } else {
                    table[at(i + 1, j)].max(table[at(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if ma[i] == mb[j] {
                out.push((Op::Same, ma[i]));
                i += 1;
                j += 1;
            } else if table[at(i + 1, j)] >= table[at(i, j + 1)] {
                out.push((Op::Del, ma[i]));
                i += 1;
            } else {
                out.push((Op::Add, mb[j]));
                j += 1;
            }
        }
        out.extend(ma[i..].iter().map(|l| (Op::Del, *l)));
        out.extend(mb[j..].iter().map(|l| (Op::Add, *l)));
    }
    out.extend(a[a.len() - end..].iter().map(|l| (Op::Same, *l)));
    out
}

/// How many lines were added and removed.
pub fn counts(old: &str, new: &str) -> (usize, usize) {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let ops = script(&a, &b);
    (
        ops.iter().filter(|(op, _)| *op == Op::Add).count(),
        ops.iter().filter(|(op, _)| *op == Op::Del).count(),
    )
}

/// A unified patch of the changes (empty when there are none).
pub fn unified(old: &str, new: &str, old_name: &str, new_name: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let ops = script(&a, &b);
    if ops.iter().all(|(op, _)| *op == Op::Same) {
        return String::new();
    }
    const CONTEXT: usize = 3;
    // Where the changes are, with their context around.
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, (op, _))| *op != Op::Same)
        .map(|(i, _)| i)
        .collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for i in changed {
        let (from, to) = (i.saturating_sub(CONTEXT), (i + CONTEXT + 1).min(ops.len()));
        match ranges.last_mut() {
            Some(last) if from <= last.1 => last.1 = to,
            _ => ranges.push((from, to)),
        }
    }
    let mut out = format!("--- {old_name}\n+++ {new_name}\n");
    for (from, to) in ranges {
        let before = &ops[..from];
        let (old_start, new_start) = (
            before.iter().filter(|(op, _)| *op != Op::Add).count() + 1,
            before.iter().filter(|(op, _)| *op != Op::Del).count() + 1,
        );
        let hunk = &ops[from..to];
        let (old_len, new_len) = (
            hunk.iter().filter(|(op, _)| *op != Op::Add).count(),
            hunk.iter().filter(|(op, _)| *op != Op::Del).count(),
        );
        out.push_str(&format!(
            "@@ -{old_start},{old_len} +{new_start},{new_len} @@\n"
        ));
        for (op, line) in hunk {
            out.push(match op {
                Op::Same => ' ',
                Op::Del => '-',
                Op::Add => '+',
            });
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_changed_is_an_empty_patch() {
        assert_eq!(unified("a\nb\n", "a\nb\n", "x", "y"), "");
        assert_eq!(counts("a\nb", "a\nb"), (0, 0));
    }

    #[test]
    fn a_change_is_a_hunk_with_its_context() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";
        let new = "1\n2\n3\n4\n5\nsix\n7\n8\n9\n10\n11\n12\n";
        let patch = unified(old, new, "before", "after");
        assert_eq!(
            patch,
            "--- before\n+++ after\n@@ -3,7 +3,7 @@\n 3\n 4\n 5\n-6\n+six\n 7\n 8\n 9\n"
        );
        assert_eq!(counts(old, new), (1, 1));
    }

    #[test]
    fn far_changes_make_two_hunks_and_near_ones_one() {
        let old: Vec<String> = (1..=30).map(|n| n.to_string()).collect();
        let mut new = old.clone();
        new[1] = "two".into();
        new[27] = "twenty-eight".into();
        let patch = unified(&old.join("\n"), &new.join("\n"), "a", "b");
        assert_eq!(patch.matches("@@ -").count(), 2, "{patch}");
        let mut near = old.clone();
        near[1] = "two".into();
        near[5] = "six".into();
        assert_eq!(
            unified(&old.join("\n"), &near.join("\n"), "a", "b")
                .matches("@@ -")
                .count(),
            1
        );
    }

    #[test]
    fn lines_added_and_removed_at_the_ends_are_told() {
        let patch = unified("b\nc", "a\nb\nc\nd", "x", "y");
        assert!(patch.contains("+a\n") && patch.contains("+d\n") && !patch.contains("\n-"));
        assert_eq!(counts("b\nc", "a\nb\nc\nd"), (2, 0));
        assert_eq!(counts("a", ""), (0, 1));
        assert!(unified("", "x", "p", "q").contains("+x"));
    }

    #[test]
    fn a_huge_middle_does_not_ask_for_a_huge_table() {
        let old: Vec<String> = (0..3000).map(|n| format!("a{n}")).collect();
        let new: Vec<String> = (0..3000).map(|n| format!("b{n}")).collect();
        let (added, removed) = counts(&old.join("\n"), &new.join("\n"));
        assert_eq!((added, removed), (3000, 3000));
    }
}
