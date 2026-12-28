use super::url_label;

#[test]
fn the_address_of_a_page_is_said_without_its_scheme() {
    for (url, said) in [
        ("about:blank", None),
        ("", None),
        ("https://example.com/", Some("example.com")),
        (
            "https://example.com/a/b?c=1#d",
            Some("example.com/a/b?c=1#d"),
        ),
        ("file:///tmp/a.html", Some("/tmp/a.html")),
        (
            "https://kagi.com/search?token=secret&q=x",
            Some("kagi.com/search?q=x"),
        ),
        (
            "https://kagi.com/search?token=secret",
            Some("kagi.com/search"),
        ),
    ] {
        assert_eq!(url_label(url).as_deref(), said, "{url}");
    }
}
