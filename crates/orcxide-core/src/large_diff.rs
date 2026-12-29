// The limits beyond which a diff is not drawn follow Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/source-control/diff/large-diff-render-limit.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The size beyond which the diff of a file is not drawn.

/// The most lines a side of a file may have for its diff to be drawn.
pub const MAX_DIFF_LINES: usize = 120_000;
/// The most characters both sides may have together.
pub const MAX_DIFF_CHARACTERS: usize = 6_000_000;

/// How large a diff is that is not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LargeDiff {
    pub original: usize,
    pub modified: usize,
    pub characters: usize,
}

impl LargeDiff {
    /// Whether it is the lines that are too many, not the characters.
    #[must_use]
    pub const fn by_lines(self) -> bool {
        self.original > MAX_DIFF_LINES || self.modified > MAX_DIFF_LINES
    }
}

/// The size of a patch of one file when it is beyond the limits. The patch has all of the file around its changes
/// where that is so.
#[must_use]
pub fn large_diff(patch: &str) -> Option<LargeDiff> {
    let mut size = LargeDiff {
        original: 0,
        modified: 0,
        characters: 0,
    };
    // What comes before the first part names the file.
    for line in patch.lines().skip_while(|line| !line.starts_with("@@ ")) {
        let (old, new) = match line.bytes().next() {
            Some(b' ') => (true, true),
            Some(b'-') => (true, false),
            Some(b'+') => (false, true),
            _ => (false, false),
        };
        if old || new {
            let characters = line.chars().count();
            size.original += usize::from(old);
            size.modified += usize::from(new);
            size.characters += characters * (usize::from(old) + usize::from(new));
        }
    }
    (size.by_lines() || size.characters > MAX_DIFF_CHARACTERS).then_some(size)
}

/// What names the file of a patch, without any of its lines.
#[must_use]
pub fn patch_header(patch: &str) -> String {
    patch
        .split_inclusive('\n')
        .take_while(|line| !line.starts_with("@@ "))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{MAX_DIFF_LINES, large_diff, patch_header};

    #[test]
    fn only_a_patch_beyond_the_limits_is_large() {
        let head = "diff --git a/a b/a\n--- a/a\n+++ b/a\n";
        let small = format!("{head}@@ -1 +1 @@\n-a\n+b\n");
        assert_eq!(large_diff(&small), None);
        let long = format!("{head}@@ -1 +1 @@\n{}", "+x\n".repeat(MAX_DIFF_LINES + 1));
        let size = large_diff(&long).expect("large");
        assert_eq!((size.original, size.modified), (0, MAX_DIFF_LINES + 1));
        assert!(size.by_lines());
        assert_eq!(patch_header(&long), head);
        let wide = format!("{head}@@ -1 +1 @@\n+{}\n", "x".repeat(6_000_000));
        assert!(!large_diff(&wide).expect("large").by_lines());
    }
}
