//! A unified diff between two texts, for showing a patch to the user.
//!
//! Port of the legacy `src/main/sandbox/diff.ts:22-60`: hunks with three lines of context, the
//! same longest-common-subsequence alignment and the same fallback that shows the whole file
//! replaced when an alignment is too large to hold. The patch itself is applied from whole file
//! contents, so this text only has to be right to read, never to replay.
use ada_domain::PatchStatus;

/// Above this many line pairs the diff shows the whole file replaced instead of an alignment.
pub const ALIGN_CAP: usize = 4_000_000;

/// Lines of context around each change.
pub const CONTEXT: usize = 3;

/// Above this many lines on either side, the file is shown replaced rather than aligned.
pub const LINE_LIMIT: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Space,
    Remove,
    Add,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Op {
    kind: Kind,
    line: String,
    a: usize,
    b: usize,
}

/// The lines of `text`, without a trailing empty line. `str::lines` splits on `\n` and drops the
/// `\r` of a `\r\n`, exactly like the legacy `split(/\r?\n/)` plus its `pop` of the last empty.
fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.lines().collect()
    }
}

/// Line operations turning `a` into `b`, by longest common subsequence.
fn diff_lines(a: &[&str], b: &[&str]) -> Vec<Op> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 || n > LINE_LIMIT || m > LINE_LIMIT || n.saturating_mul(m) > ALIGN_CAP {
        let mut ops: Vec<Op> = a
            .iter()
            .enumerate()
            .map(|(i, line)| Op {
                kind: Kind::Remove,
                line: (*line).to_owned(),
                a: i,
                b: 0,
            })
            .collect();
        ops.extend(b.iter().enumerate().map(|(j, line)| Op {
            kind: Kind::Add,
            line: (*line).to_owned(),
            a: n,
            b: j,
        }));
        return ops;
    }
    let width = m + 1;
    let mut lcs = vec![0u32; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * width + j] = if a[i] == b[j] {
                lcs[(i + 1) * width + j + 1] + 1
            } else {
                lcs[(i + 1) * width + j].max(lcs[i * width + j + 1])
            };
        }
    }
    let mut ops = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            ops.push(Op {
                kind: Kind::Space,
                line: a[i].to_owned(),
                a: i,
                b: j,
            });
            i += 1;
            j += 1;
        } else if lcs[(i + 1) * width + j] >= lcs[i * width + j + 1] {
            ops.push(Op {
                kind: Kind::Remove,
                line: a[i].to_owned(),
                a: i,
                b: j,
            });
            i += 1;
        } else {
            ops.push(Op {
                kind: Kind::Add,
                line: b[j].to_owned(),
                a: i,
                b: j,
            });
            j += 1;
        }
    }
    while i < n {
        ops.push(Op {
            kind: Kind::Remove,
            line: a[i].to_owned(),
            a: i,
            b: j,
        });
        i += 1;
    }
    while j < m {
        ops.push(Op {
            kind: Kind::Add,
            line: b[j].to_owned(),
            a: i,
            b: j,
        });
        j += 1;
    }
    ops
}

/// `--- a/<path>` / `+++ b/<path>` and hunks with three lines of context; `""` when nothing
/// changed. An added file starts at `/dev/null` and a deleted one ends there, as in the legacy.
pub fn unified(before: &str, after: &str, path: &str, status: PatchStatus) -> String {
    let a = lines(before);
    let b = lines(after);
    let ops = diff_lines(&a, &b);
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| op.kind != Kind::Space)
        .map(|(index, _)| index)
        .collect();
    if changed.is_empty() {
        return String::new();
    }
    let mut out = vec![
        format!(
            "--- {}",
            if status == PatchStatus::Added {
                "/dev/null".to_owned()
            } else {
                format!("a/{path}")
            }
        ),
        format!(
            "+++ {}",
            if status == PatchStatus::Deleted {
                "/dev/null".to_owned()
            } else {
                format!("b/{path}")
            }
        ),
    ];
    let mut k = 0;
    while k < changed.len() {
        let start = changed[k].saturating_sub(CONTEXT);
        let mut end = (changed[k] + CONTEXT + 1).min(ops.len());
        while k + 1 < changed.len() && changed[k + 1].saturating_sub(CONTEXT) <= end {
            k += 1;
            end = (changed[k] + CONTEXT + 1).min(ops.len());
        }
        k += 1;
        let hunk = &ops[start..end];
        let a_count = hunk.iter().filter(|op| op.kind != Kind::Add).count();
        let b_count = hunk.iter().filter(|op| op.kind != Kind::Remove).count();
        let a_start = hunk
            .iter()
            .find(|op| op.kind != Kind::Add)
            .map_or_else(|| hunk[0].a, |op| op.a + 1);
        let b_start = hunk
            .iter()
            .find(|op| op.kind != Kind::Remove)
            .map_or_else(|| hunk[0].b, |op| op.b + 1);
        out.push(format!("@@ -{a_start},{a_count} +{b_start},{b_count} @@"));
        for op in hunk {
            let sign = match op.kind {
                Kind::Space => ' ',
                Kind::Remove => '-',
                Kind::Add => '+',
            };
            out.push(format!("{sign}{}", op.line));
        }
    }
    out.join("\n")
}

/// How many lines a rendered diff adds and removes, skipping the `+++`/`---` headers.
pub fn count_changes(diff: &str) -> (u32, u32) {
    let (mut added, mut removed) = (0u32, 0u32);
    for line in diff.split('\n') {
        if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
        }
    }
    (added, removed)
}

