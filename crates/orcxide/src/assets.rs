//! The pictures the program carries: the whole set of GPUI Kit, and its own.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString, assets::AllAssets};

/// The icons of the statuses that the set of GPUI Kit has nothing alike.
const OWN: [(&str, &[u8]); 3] = [
    (
        "orcxide/status-done.svg",
        include_bytes!("../assets/icons/status-done.svg"),
    ),
    (
        "orcxide/status-progress.svg",
        include_bytes!("../assets/icons/status-progress.svg"),
    ),
    (
        "orcxide/status-review.svg",
        include_bytes!("../assets/icons/status-review.svg"),
    ),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match OWN.iter().find(|(own, _)| *own == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let own = OWN.iter().filter(|(own, _)| own.starts_with(path));
        let mut listed: Vec<SharedString> = own.map(|(own, _)| (*own).into()).collect();
        listed.extend(AllAssets.list(path)?);
        Ok(listed)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;

    use super::{Assets, OWN};

    #[test]
    fn its_own_pictures_are_found_beside_those_of_the_kit() {
        for (path, _) in OWN {
            assert!(Assets.load(path).expect("loaded").is_some(), "{path}");
        }
        assert!(Assets.load("icons/check.svg").expect("loaded").is_some());
    }
}
