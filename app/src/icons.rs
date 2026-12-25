//! The icons, drawn by `icons.py`: each in three sizes.

macro_rules! icons {
    ($($name:literal)*) => {
        /// The drawing of an icon: `check`, `check-small`, `check-big`.
        pub fn drawing(path: &str) -> Option<&'static [u8]> {
            match path {
                $(
                    $name => Some(include_bytes!(concat!("../assets/", $name, ".svg"))),
                    concat!($name, "-small") => {
                        Some(include_bytes!(concat!("../assets/", $name, "-small.svg")))
                    }
                    concat!($name, "-big") => {
                        Some(include_bytes!(concat!("../assets/", $name, "-big.svg")))
                    }
                )*
                _ => None,
            }
        }

        /// The same icon for a button. One that has a size already keeps it.
        pub fn small(name: &'static str) -> &'static str {
            match name {
                $($name => concat!($name, "-small"),)*
                other => other,
            }
        }
    };
}

icons!(
    "agent" "brain" "branch" "check" "close" "codex" "command" "comment" "commit" "copilot" "copy" "cup"
    "doing" "done" "down" "edit" "error" "eye" "file-code" "file-image" "file-text" "files"
    "fold" "folder" "globe" "history" "keyboard" "kiro" "left" "minus" "more" "note"
    "pin" "play" "plug" "plus" "pull" "refresh" "right" "search" "sidebar" "sliders" "split" "tasks"
    "terminal" "todo" "trash" "trees" "undo" "unfold" "up" "user" "warning" "zoom"
);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// One that is asked for and not there leaves a hole nobody is told about.
    #[test]
    fn every_icon_asked_for_is_there() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in std::fs::read_dir(source).unwrap() {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            for name in text
                .split('"')
                .filter(|w| w.ends_with("-big") || w.ends_with("-small"))
            {
                let plain =
                    name.len() > 6 && name.bytes().all(|b| b == b'-' || b.is_ascii_lowercase());
                assert!(!plain || drawing(name).is_some(), "{name}");
            }
        }
    }

    /// A straight line is one pixel wide and lies in the middle of a pixel, at every size.
    #[test]
    fn straight_lines_are_sharp() {
        for (name, size) in [("split-small", 14.), ("split", 18.), ("split-big", 20.)] {
            let text = std::str::from_utf8(drawing(name).unwrap()).unwrap();
            assert!(text.contains(&format!("viewBox=\"0 0 {size} {size}\"")));
            assert!(text.contains("stroke-width=\"1\""), "{name}");
            let x = text
                .split("d=\"M")
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap();
            assert_eq!(x.parse::<f64>().unwrap(), size / 2. - 0.5, "{name}");
        }
        assert_eq!(small("split"), "split-small");
        assert_eq!(small("split-big"), "split-big");
        assert_eq!(drawing("nothing"), None);
    }
}
