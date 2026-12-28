# Working on Hefest

Two programs are built from the same code:

```
shared/     the core: git, terminals, agents, the editor's engine, language servers, the brain, …
tui/        Hefest in a terminal, `hefest`
desktop/    Hefest in its own window, `Hefest.app` and `Hefest.exe`
docs/  scripts/
```

`tui/` and `desktop/` draw, and take keys and the mouse; what they do with files, git and agents is in
`shared/`, which knows neither of them. `tui/app/tests/layers.rs` keeps it that way. Details in
[ARCHITECTURE.md](ARCHITECTURE.md).

```sh
cargo test --workspace                              # unit, reducer, snapshot and loop tests
cargo clippy --workspace --all-targets -- -D warnings
cargo bench -p hefest-tui-view -p hefest-editor       # render and editor benchmarks
cargo build --release && python3 -I scripts/pty_smoke.py target/release/hefest
python3 -I scripts/keys_check.py target/release/hefest  # presses every default key, both encodings
cargo insta review                                  # after intentional UI changes
(cd desktop && cargo test)                          # the version with its own window
```

## From source

The terminal version needs Rust 1.92 or newer:

```sh
cargo install --git https://github.com/illindima/hefest hefest --locked
```

A build of your own updates the same way: run it again.

## The desktop version

```sh
cd desktop
scripts/bundle.sh             # builds target/Hefest.app
scripts/bundle.sh --install   # and puts it in ~/Applications, where `hefest ui` finds it
```

On Windows, `scripts/bundle.ps1` builds `target\Hefest.exe` and `scripts/bundle.ps1 -Install` puts it where
`hefest ui` finds it. That needs the Visual Studio build tools with the Windows SDK.

On macOS it needs Xcode. Both need Rust 1.100.1, which rustup installs by itself because of
`rust-toolchain.toml`.

Paths below are inside `desktop/`.

### Its drawing

Icons are drawn on whole pixels for one size each: 18, 20 for the ones named `-big` (the title
bar and the menu) and 14 for `-small` (buttons). At any other size they blur, most of all on
displays that are not Retina. The shared heights of rows, buttons and headers follow the text
and are in `src/base/sizes.rs`.

The app's own icon, an H cut from one hot block, is `assets/app/app-icon.svg`; `scripts/app-icon.sh` makes
`assets/app/Hefest.icns` and `assets/app/Hefest.ico` from it.

### Checking it

`cargo test` covers unsaved-file questions, saving, panes, comments, keys and what the hooks
report. With `--features drive` the app follows a script and saves pictures of its real
window (`shot`, or `sharp` for one with twice the pixels); the steps are listed in `src/drive.rs`:

```sh
HEFEST_DRIVE=steps.txt cargo run --features drive -- ~/some/project
```

## A release

[RELEASING.md](RELEASING.md) says how one is built and published.
