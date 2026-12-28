//! What is asked of the text of an editor at every key and at every frame, at a cost that does not grow with it:
//! comparing two texts, or copying one, reads all of many megabytes.

use std::cell::RefCell;
use std::ops::Deref;

use gpui_kit::component::input::Rope;

/// Whether `a` and `b` are the same rope, unchanged since one was cloned from the other. Ropes that were made apart
/// are not, whatever they hold.
pub(super) fn unchanged(a: &Rope, b: &Rope) -> bool {
    ropey::extra::esoterica::ropes_are_instances(a, b)
}

/// A text as it was read from its file or written to it last, which the one of the editor is compared with.
pub(super) struct Disk {
    text: String,
    /// The text of the editor that was compared last, and what came of it.
    compared: RefCell<Option<(Rope, bool)>>,
}

impl Disk {
    /// Whether the editor holds what the file does. Read again only when what the editor holds is another rope.
    pub(super) fn holds(&self, typed: &Rope) -> bool {
        if typed.len() != self.text.len() {
            return false;
        }
        let mut compared = self.compared.borrow_mut();
        if let Some((seen, same)) = compared.as_ref()
            && unchanged(seen, typed)
        {
            return *same;
        }
        let same = *typed == self.text.as_str();
        *compared = Some((typed.clone(), same));
        same
    }
}

impl From<String> for Disk {
    fn from(text: String) -> Self {
        Self {
            text,
            compared: RefCell::default(),
        }
    }
}

impl Deref for Disk {
    type Target = String;

    fn deref(&self) -> &String {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::{Rope, RopeExt as _};

    use super::{Disk, unchanged};

    #[test]
    fn a_text_is_compared_with_the_one_of_the_disk() {
        let text = "line\n".repeat(10_000);
        let disk = Disk::from(text.clone());
        let typed = Rope::from(text.as_str());
        assert!(unchanged(&typed, &typed.clone()));
        assert!(!unchanged(&typed, &Rope::from(text.as_str())));
        assert!(disk.holds(&typed));
        assert!(disk.holds(&typed));
        // The same length, and not the same text.
        let mut other = typed.clone();
        other.replace(0..1, "L");
        assert!(!unchanged(&typed, &other));
        assert!(!disk.holds(&other));
        other.replace(0..1, "l");
        assert!(disk.holds(&other));
        assert!(!disk.holds(&Rope::from("line\n")));
    }
}
