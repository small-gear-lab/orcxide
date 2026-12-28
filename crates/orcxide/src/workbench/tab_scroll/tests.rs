use super::{Overflow, overflow, thumb};

#[test]
fn a_strip_has_more_on_the_side_that_is_scrolled_away() {
    let of = |any, before, after| Overflow { any, before, after };
    assert_eq!(overflow(0., 0.), of(false, false, false));
    assert_eq!(overflow(0., 300.), of(true, false, true));
    assert_eq!(overflow(100., 300.), of(true, true, true));
    assert_eq!(overflow(300., 300.), of(true, true, false));
}

#[test]
fn the_thumb_shows_how_much_is_seen_and_where() {
    assert_eq!(thumb(200., 0., 200.), (100., 0.));
    assert_eq!(thumb(200., 200., 200.), (100., 100.));
    // Never too small to take hold of.
    assert_eq!(thumb(100., 0., 100_000.), (18., 0.));
}
