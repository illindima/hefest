//! The icons, drawn by `scripts/icons.py`: each in three sizes.

macro_rules! icons {
    ($($name:literal)*) => {
        /// The drawing of an icon: `check`, `check-small`, `check-big`.
        pub fn drawing(path: &str) -> Option<&'static [u8]> {
            match path {
                $(
                    $name => Some(include_bytes!(concat!("../../assets/icons/", $name, ".svg"))),
                    concat!($name, "-small") => {
                        Some(include_bytes!(concat!("../../assets/icons/", $name, "-small.svg")))
                    }
                    concat!($name, "-big") => {
                        Some(include_bytes!(concat!("../../assets/icons/", $name, "-big.svg")))
                    }
                )*
                _ => None,
            }
        }

        /// The same icon for a toolbar. One that has a size already keeps it.
        pub fn big(name: &'static str) -> &'static str {
            match name {
                $($name => concat!($name, "-big"),)*
                other => other,
            }
        }
    };
}

icons!(
    "above" "agent" "asking" "brain" "branch" "bug" "changes" "check" "close" "codex" "command" "comment" "commit" "copilot" "copy" "cup" "cut"
    "doing" "done" "down" "edit" "error" "eye" "file" "file-code" "file-image" "file-text" "files"
    "fold" "folder" "globe" "grip" "history" "keyboard" "kiro" "layout" "left" "mic" "minus" "more" "note"
    "panes" "pin" "play" "plug" "plus" "pull" "push" "refresh" "right" "search" "shelf" "sidebar" "simple" "sliders" "split" "split-down" "stop" "tasks"
    "terminal" "theme" "todo" "trash" "trees" "undo" "unfold" "up" "user" "voice" "warning" "window" "working" "zoom"
);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// One that is asked for and not there leaves a hole nobody is told about.
    #[test]
    fn every_icon_asked_for_is_there() {
        let mut folders = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut seen = 0;
        while let Some(folder) = folders.pop() {
            for file in std::fs::read_dir(folder).unwrap() {
                let file = file.unwrap().path();
                if file.is_dir() {
                    folders.push(file);
                    continue;
                }
                let text = std::fs::read_to_string(file).unwrap();
                let named = |w: &&str| w.ends_with("-big") || w.ends_with("-small");
                for name in text.split('"').filter(named) {
                    let plain =
                        name.len() > 6 && name.bytes().all(|b| b == b'-' || b.is_ascii_lowercase());
                    assert!(!plain || drawing(name).is_some(), "{name}");
                    seen += 1;
                }
                // Put together, so that this is not taken for such a call.
                for call in ["icon", "Choice::new"].map(|c| format!("{c}(")) {
                    // The name may be on a line of its own.
                    let named = text.split(&call).skip(1);
                    let named = named.filter_map(|c| c.trim_start().strip_prefix('"'));
                    for name in named.filter_map(|c| c.split('"').next()) {
                        assert!(drawing(name).is_some(), "{name}");
                        seen += 1;
                    }
                }
            }
        }
        assert!(seen > 20, "{seen}");
    }

    /// A straight line is two pixels wide and lies between two pixels, at every size.
    #[test]
    fn straight_lines_are_sharp() {
        for (name, size) in [("split-small", 14.), ("split", 18.), ("split-big", 20.)] {
            let text = std::str::from_utf8(drawing(name).unwrap()).unwrap();
            assert!(text.contains(&format!("viewBox=\"0 0 {size} {size}\"")));
            assert!(text.contains("stroke-width=\"2\""), "{name}");
            let x = text
                .split("d=\"M")
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap();
            assert_eq!(x.parse::<f64>().unwrap(), size / 2., "{name}");
        }
        assert_eq!(big("split"), "split-big");
        assert_eq!(big("split-small"), "split-small");
        assert_eq!(drawing("nothing"), None);
    }
}
