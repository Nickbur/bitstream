//! The asset source: Bitstream's own icon set (passport, "Icons") under
//! `icons/`, and the component library's default icons for everything else.

use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

/// Own icons, drawn on the 16 grid with sharp corners and square line ends.
const ICONS: [(&str, &[u8]); 13] = [
    ("icons/play.svg", include_bytes!("../assets/icons/play.svg")),
    (
        "icons/pause.svg",
        include_bytes!("../assets/icons/pause.svg"),
    ),
    ("icons/stop.svg", include_bytes!("../assets/icons/stop.svg")),
    (
        "icons/previous.svg",
        include_bytes!("../assets/icons/previous.svg"),
    ),
    ("icons/next.svg", include_bytes!("../assets/icons/next.svg")),
    ("icons/open.svg", include_bytes!("../assets/icons/open.svg")),
    ("icons/menu.svg", include_bytes!("../assets/icons/menu.svg")),
    (
        "icons/minimize.svg",
        include_bytes!("../assets/icons/minimize.svg"),
    ),
    (
        "icons/close.svg",
        include_bytes!("../assets/icons/close.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../assets/icons/search.svg"),
    ),
    (
        "icons/shuffle.svg",
        include_bytes!("../assets/icons/shuffle.svg"),
    ),
    (
        "icons/repeat.svg",
        include_bytes!("../assets/icons/repeat.svg"),
    ),
    (
        "icons/repeat-one.svg",
        include_bytes!("../assets/icons/repeat-one.svg"),
    ),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ICONS.iter().find(|(name, _)| *name == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names: Vec<SharedString> = ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect();
        // A library icon with an own icon of the same name is replaced by it.
        for name in gpui_kit::assets::Assets.list(path)? {
            if !ICONS.iter().any(|(own, _)| *own == name.as_ref()) {
                names.push(name);
            }
        }
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_icons_come_from_the_repository() {
        let play = Assets.load("icons/play.svg").unwrap().unwrap();
        assert!(std::str::from_utf8(&play).unwrap().contains("<svg"));
    }

    #[test]
    fn every_own_icon_is_listed_once() {
        let mut names = Assets.list("icons/").unwrap();
        names.retain(|name| ICONS.iter().any(|(own, _)| *own == name.as_ref()));
        assert_eq!(names.len(), ICONS.len());
    }

    #[test]
    fn the_library_icons_are_still_served() {
        // The library's default set names its icons by their Lucide file names.
        assert!(Assets.load("icons/check.svg").unwrap().is_some());
    }
}
