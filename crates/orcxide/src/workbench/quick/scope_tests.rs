use std::path::PathBuf;

use super::{Scopes, new_in, toggled};

#[test]
fn one_scope_stays_listed_and_all_of_them_are_all() {
    let (a, b) = (Some(PathBuf::from("/a")), Some(PathBuf::from("/b")));
    let all = Scopes::from([None, a.clone(), b.clone()]);
    let without_b = toggled(None, &all, b.as_ref());
    assert_eq!(without_b, Some(Scopes::from([None, a.clone()])));
    assert_eq!(toggled(without_b.as_ref(), &all, b.as_ref()), None);
    let only_a = Scopes::from([a.clone()]);
    assert_eq!(
        toggled(Some(&only_a), &all, a.as_ref()),
        Some(only_a.clone())
    );

    // A new command goes into the one scope that is listed, else to the project that is shown.
    assert_eq!(new_in(Some(&only_a), b.clone()), a);
    assert_eq!(new_in(Some(&Scopes::from([None])), b.clone()), None);
    assert_eq!(new_in(None, b.clone()), b);
}
