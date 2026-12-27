//! Patches made from a part of a diff, for `git apply`: this is how a single
//! hunk, or a few lines, are staged, unstaged or discarded.
//!
//! The side of the diff the patch is applied to (the old one, or the new one
//! when applying in reverse) must be kept whole, or git would not find where
//! the change goes. The other side is what the file becomes: it only gets the
//! selected changes.

use std::collections::BTreeSet;

use super::repo::{FileDiff, Hunk, LineKind, PatchInfo, PatchKind};

const NO_NEWLINE: &[u8] = b"\n\\ No newline at end of file\n";

/// The added and removed lines of a hunk, as indexes in `diff.lines`. Empty if
/// the hunk cannot be applied.
pub fn hunk_changes(diff: &FileDiff, hunk: usize) -> BTreeSet<usize> {
    match diff.hunks.get(hunk) {
        Some(h) if is_complete(diff, hunk) => {
            h.lines.clone().filter(|&i| is_change(diff, i)).collect()
        }
        _ => BTreeSet::new(),
    }
}

/// Whether a line can be part of a patch.
pub fn is_selectable(diff: &FileDiff, line: usize) -> bool {
    diff.patch.is_some()
        && is_change(diff, line)
        && diff
            .hunks
            .iter()
            .position(|h| h.lines.contains(&line))
            .is_some_and(|h| is_complete(diff, h))
}

/// A patch with only the `selected` lines of the diff, meant to be applied in
/// reverse or not. `None` if there is nothing to apply.
pub fn build(diff: &FileDiff, selected: &BTreeSet<usize>, reverse: bool) -> Option<Vec<u8>> {
    let info = diff.patch.as_ref()?;
    let mut body = Vec::new();
    // Lines added by the previous hunks of the patch.
    let mut offset = 0;
    for (i, hunk) in diff.hunks.iter().enumerate() {
        if !is_complete(diff, i) || !hunk.lines.clone().any(|l| is_picked(diff, selected, l)) {
            continue;
        }
        let mut lines = hunk_lines(diff, hunk, selected, reverse);
        end_lines(&mut lines, reverse);
        write_hunk(&mut body, hunk, &lines, reverse, &mut offset);
    }
    if body.is_empty() {
        return None;
    }
    let whole = (0..diff.lines.len()).all(|l| !is_change(diff, l) || selected.contains(&l));
    let mut patch = header(info, whole, reverse);
    patch.extend(body);
    Some(patch)
}

/// Only the last hunk of a truncated diff misses some of its lines.
fn is_complete(diff: &FileDiff, hunk: usize) -> bool {
    !diff.truncated || hunk + 1 < diff.hunks.len()
}

fn is_change(diff: &FileDiff, line: usize) -> bool {
    diff.lines
        .get(line)
        .is_some_and(|l| matches!(l.kind, LineKind::Added | LineKind::Removed))
}

fn is_picked(diff: &FileDiff, selected: &BTreeSet<usize>, line: usize) -> bool {
    selected.contains(&line) && is_change(diff, line)
}

/// A line of the patch: `' '`, `'+'` or `'-'`, and its content.
type Line = (u8, Vec<u8>);

fn hunk_lines(
    diff: &FileDiff,
    hunk: &Hunk,
    selected: &BTreeSet<usize>,
    reverse: bool,
) -> Vec<Line> {
    let mut out = Vec::new();
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    let flush = |out: &mut Vec<Line>, removed: &mut Vec<usize>, added: &mut Vec<usize>| {
        for i in order(removed, added, selected, reverse) {
            let line = &diff.lines[i];
            let is_added = line.kind == LineKind::Added;
            let sign = match (selected.contains(&i), is_added) {
                (true, true) => b'+',
                (true, false) => b'-',
                // Already there, and it stays.
                (false, _) if is_added == reverse => b' ',
                // Not there, and it must not appear.
                (false, _) => continue,
            };
            out.push((sign, line.raw.clone()));
        }
        removed.clear();
        added.clear();
    };
    for i in hunk.lines.clone() {
        let line = &diff.lines[i];
        match line.kind {
            LineKind::Removed => removed.push(i),
            LineKind::Added => added.push(i),
            LineKind::Context => {
                flush(&mut out, &mut removed, &mut added);
                out.push((b' ', line.raw.clone()));
            }
            // "No newline at end of file": known from the line itself.
            LineKind::Hunk | LineKind::Info => {}
        }
    }
    flush(&mut out, &mut removed, &mut added);
    out
}

/// Order of the lines of a block of changes. It only matters when some of them
/// are not selected: a replaced line must stay where it was among the others.
fn order(
    removed: &[usize],
    added: &[usize],
    selected: &BTreeSet<usize>,
    reverse: bool,
) -> Vec<usize> {
    let is_selected = |i: &usize| selected.contains(i);
    if removed.len() != added.len() {
        // Selected additions go right after the lines they replace; the other
        // way round, restored lines go right before their replacement.
        if reverse {
            if let Some(at) = added.iter().position(is_selected) {
                return [&added[..at], removed, &added[at..]].concat();
            }
        } else if let Some(last) = removed.iter().rposition(is_selected) {
            let (before, after) = removed.split_at(last + 1);
            return [before, added, after].concat();
        }
    }
    // Most likely, each line was replaced by the one at the same place.
    (0..removed.len().max(added.len()))
        .flat_map(|i| [removed.get(i), added.get(i)])
        .flatten()
        .copied()
        .collect()
}

/// A last line without end of line needs one if the patch puts others after it.
fn end_lines(lines: &mut Vec<Line>, reverse: bool) {
    let made = if reverse { b'-' } else { b'+' };
    let in_result = |sign: u8| sign == b' ' || sign == made;
    let Some(last) = lines.iter().rposition(|(sign, _)| in_result(*sign)) else {
        return;
    };
    let mut i = 0;
    let mut end = last;
    while i < end {
        let (sign, content) = &mut lines[i];
        if in_result(*sign) && !content.ends_with(b"\n") {
            let mut ended = content.clone();
            ended.push(b'\n');
            if *sign == b' ' {
                // Only the result changes: the line is replaced by itself.
                let bare = std::mem::take(content);
                let pair = if reverse {
                    [(b'-', ended), (b'+', bare)]
                } else {
                    [(b'-', bare), (b'+', ended)]
                };
                lines.splice(i..=i, pair);
                i += 1;
                end += 1;
            } else {
                *content = ended;
            }
        }
        i += 1;
    }
}

fn write_hunk(out: &mut Vec<u8>, hunk: &Hunk, lines: &[Line], reverse: bool, offset: &mut i64) {
    let count = |other: u8| lines.iter().filter(|(sign, _)| *sign != other).count() as i64;
    let (old, new) = (count(b'+'), count(b'-'));
    let (target, result, start) = if reverse {
        (new, old, hunk.new_start)
    } else {
        (old, new, hunk.old_start)
    };
    // An empty side is numbered from the line before it.
    let first = i64::from(start) + i64::from(target == 0);
    let result_start = first + *offset - i64::from(result == 0);
    *offset += result - target;
    let (old_start, new_start) = if reverse {
        (result_start, i64::from(start))
    } else {
        (i64::from(start), result_start)
    };
    out.extend(format!("@@ -{old_start},{old} +{new_start},{new} @@\n").bytes());
    for (sign, content) in lines {
        out.push(*sign);
        match content.strip_suffix(b"\n") {
            Some(_) => out.extend(content),
            None => {
                out.extend(content);
                out.extend(NO_NEWLINE);
            }
        }
    }
}

/// `whole`: the patch has all the changes of the file.
fn header(info: &PatchInfo, whole: bool, reverse: bool) -> Vec<u8> {
    let (a, b) = (quote("a/", &info.path), quote("b/", &info.path));
    // Unstaging a part of a new file leaves the rest of it in the index, and
    // staging a part of a deletion keeps the file: these are modifications.
    let kind = match info.kind {
        PatchKind::Added(_) if reverse && !whole => PatchKind::Modified,
        PatchKind::Deleted(_) if !reverse && !whole => PatchKind::Modified,
        kind => kind,
    };
    let (mode, old, new) = match kind {
        PatchKind::Modified => (String::new(), a.as_str(), b.as_str()),
        PatchKind::Added(mode) => (
            format!("new file mode {mode:06o}\n"),
            "/dev/null",
            b.as_str(),
        ),
        PatchKind::Deleted(mode) => (
            format!("deleted file mode {mode:06o}\n"),
            a.as_str(),
            "/dev/null",
        ),
    };
    format!("diff --git {a} {b}\n{mode}--- {old}\n+++ {new}\n").into_bytes()
}

/// Quotes a path like git does, so that any character is accepted.
fn quote(prefix: &str, path: &str) -> String {
    let mut out = format!("\"{prefix}");
    for b in path.bytes() {
        match b {
            b'"' | b'\\' => out.extend(['\\', b as char]),
            b' '..=b'~' => out.push(b as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::repo::DiffLine;

    /// A diff from `(old_start, new_start, lines)`; a line ending with `$` has
    /// no end of line.
    fn diff(kind: PatchKind, hunks: &[(u32, u32, &[&str])]) -> FileDiff {
        let mut out = FileDiff {
            patch: Some(PatchInfo {
                path: "a.txt".into(),
                kind,
            }),
            ..Default::default()
        };
        let mut push = |kind, raw: String| {
            out.lines.push(DiffLine {
                kind,
                old_no: None,
                new_no: None,
                text: raw.clone(),
                raw: raw.into_bytes(),
            });
            out.lines.len()
        };
        for (old_start, new_start, lines) in hunks {
            let start = push(LineKind::Hunk, "@@".into());
            let mut end = start;
            for l in *lines {
                let kind = match l.as_bytes()[0] {
                    b'+' => LineKind::Added,
                    b'-' => LineKind::Removed,
                    _ => LineKind::Context,
                };
                end = match l[1..].strip_suffix('$') {
                    Some(bare) => {
                        push(kind, bare.into());
                        push(LineKind::Info, "\\ No newline at end of file".into())
                    }
                    None => push(kind, format!("{}\n", &l[1..])),
                };
            }
            out.hunks.push(Hunk {
                old_start: *old_start,
                new_start: *new_start,
                lines: start..end,
            });
        }
        out
    }

    /// The hunks of the patch made with the given lines (`"+x"`, `"-y"`…).
    fn hunks(diff: &FileDiff, picked: &[&str], reverse: bool) -> String {
        let selected = diff
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                let sign = match l.kind {
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                    _ => return false,
                };
                picked.contains(&format!("{sign}{}", l.text.trim_end()).as_str())
            })
            .map(|(i, _)| i)
            .collect::<BTreeSet<_>>();
        assert_eq!(selected.len(), picked.len());
        let patch = String::from_utf8(build(diff, &selected, reverse).unwrap()).unwrap();
        patch[patch.find("@@").unwrap()..].to_owned()
    }

    #[test]
    fn a_whole_hunk_leaves_the_others_out() {
        let d = diff(
            PatchKind::Modified,
            &[
                (1, 1, &[" a", "+b", "+c", " d"]),
                (10, 12, &[" x", "-y", " z"]),
            ],
        );
        // The first hunk is not applied: the second one starts at its old place.
        let patch = build(&d, &hunk_changes(&d, 1), false).unwrap();
        assert_eq!(
            String::from_utf8(patch).unwrap(),
            "diff --git \"a/a.txt\" \"b/a.txt\"\n--- \"a/a.txt\"\n+++ \"b/a.txt\"\n\
             @@ -10,3 +10,2 @@\n x\n-y\n z\n"
        );
        // In reverse, the first hunk is there and stays there.
        assert_eq!(hunks(&d, &["-y"], true), "@@ -12,3 +12,2 @@\n x\n-y\n z\n");
        // Both.
        assert_eq!(
            hunks(&d, &["+c", "-y"], false),
            "@@ -1,2 +1,3 @@\n a\n+c\n d\n@@ -10,3 +11,2 @@\n x\n-y\n z\n"
        );
    }

    #[test]
    fn unselected_lines_depend_on_the_direction() {
        let d = diff(
            PatchKind::Modified,
            &[(1, 1, &["-gone", " mid", "+one", "+two"])],
        );
        assert_eq!(
            hunks(&d, &["+two"], false),
            "@@ -1,2 +1,3 @@\n gone\n mid\n+two\n"
        );
        assert_eq!(
            hunks(&d, &["+two"], true),
            "@@ -1,2 +1,3 @@\n mid\n one\n+two\n"
        );
    }

    #[test]
    fn replaced_lines_stay_in_place() {
        let d = diff(PatchKind::Modified, &[(1, 1, &["-a", "-b", "+A", "+B"])]);
        assert_eq!(
            hunks(&d, &["-a", "+A"], false),
            "@@ -1,2 +1,2 @@\n-a\n+A\n b\n"
        );
        assert_eq!(
            hunks(&d, &["-b", "+B"], false),
            "@@ -1,2 +1,2 @@\n a\n-b\n+B\n"
        );
        assert_eq!(
            hunks(&d, &["-a", "+A"], true),
            "@@ -1,2 +1,2 @@\n-a\n+A\n B\n"
        );
        // Not as many lines on both sides: next to the line it replaces.
        let d = diff(PatchKind::Modified, &[(1, 1, &["-a", "-b", "-c", "+A"])]);
        assert_eq!(
            hunks(&d, &["-a", "+A"], false),
            "@@ -1,3 +1,3 @@\n-a\n+A\n b\n c\n"
        );
        let d = diff(PatchKind::Modified, &[(1, 1, &["-a", "+A", "+B", "+C"])]);
        assert_eq!(
            hunks(&d, &["-a", "+C"], true),
            "@@ -1,3 +1,3 @@\n A\n B\n-a\n+C\n"
        );
    }

    #[test]
    fn missing_final_newline() {
        let d = diff(PatchKind::Modified, &[(1, 1, &["-a$", "+a", "+b$"])]);
        assert_eq!(
            hunks(&d, &["-a", "+a", "+b"], false),
            "@@ -1,1 +1,2 @@\n-a\n\\ No newline at end of file\n+a\n+b\n\\ No newline at end of file\n"
        );
        // Without the new `a`, the old one still needs an end of line.
        assert_eq!(
            hunks(&d, &["+b"], false),
            "@@ -1,1 +1,2 @@\n-a\n\\ No newline at end of file\n+a\n+b\n\\ No newline at end of file\n"
        );
        let d = diff(PatchKind::Modified, &[(1, 1, &["-a", "-b$", "+a$"])]);
        assert_eq!(
            hunks(&d, &["-b"], true),
            "@@ -1,2 +1,1 @@\n-a\n+a\n\\ No newline at end of file\n-b\n\\ No newline at end of file\n"
        );
    }

    #[test]
    fn parts_of_new_and_deleted_files() {
        let head = |d: &FileDiff, lines: &[usize], reverse| {
            let patch = build(d, &lines.iter().copied().collect(), reverse).unwrap();
            let patch = String::from_utf8(patch).unwrap();
            let header = patch.split("@@").next().unwrap();
            header.lines().skip(1).collect::<Vec<_>>().join("|")
        };
        let modified = "--- \"a/a.txt\"|+++ \"b/a.txt\"";
        let added = "new file mode 100755|--- /dev/null|+++ \"b/a.txt\"";
        let deleted = "deleted file mode 100644|--- \"a/a.txt\"|+++ /dev/null";

        let d = diff(PatchKind::Added(0o100755), &[(0, 1, &["+a", "+b"])]);
        assert_eq!(head(&d, &[1], false), added);
        assert_eq!(head(&d, &[1], true), modified);
        assert_eq!(head(&d, &[1, 2], true), added);
        assert_eq!(hunks(&d, &["+b"], false), "@@ -0,0 +1,1 @@\n+b\n");

        let d = diff(PatchKind::Deleted(0o100644), &[(1, 0, &["-a", "-b"])]);
        assert_eq!(head(&d, &[1], false), modified);
        assert_eq!(head(&d, &[1, 2], false), deleted);
        assert_eq!(head(&d, &[1], true), deleted);
    }

    #[test]
    fn truncated_hunks_cannot_be_applied() {
        let mut d = diff(
            PatchKind::Modified,
            &[(1, 1, &["+a", " b"]), (10, 11, &["+c"])],
        );
        d.truncated = true;
        assert!(is_selectable(&d, 1));
        assert!(!is_selectable(&d, 2), "context");
        assert!(!is_selectable(&d, 4), "incomplete hunk");
        assert!(hunk_changes(&d, 1).is_empty());
        assert!(build(&d, &[4].into(), false).is_none());
    }

    #[test]
    fn quotes_paths() {
        assert_eq!(quote("a/", "b c\"\\é"), r#""a/b c\"\\\303\251""#);
    }
}
