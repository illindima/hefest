# Releasing Hefest

A release is a git tag. Pushing `vX.Y.Z` runs `.github/workflows/release.yml`, which builds
every platform, then publishes a GitHub release with:

| File | For |
|---|---|
| `hefest-x86_64-unknown-linux-musl.tar.gz` | Linux x86_64 (static: any distribution) |
| `hefest-aarch64-unknown-linux-musl.tar.gz` | Linux arm64 (static) |
| `hefest-aarch64-apple-darwin.tar.gz` | macOS, Apple silicon |
| `hefest-x86_64-apple-darwin.tar.gz` | macOS, Intel |
| `hefest-x86_64-pc-windows-msvc.zip` | Windows x64 (and Windows on Arm, emulated) |
| `hefest-app-aarch64-apple-darwin.tar.gz` | the app for macOS, Apple silicon |
| `hefest-app-x86_64-apple-darwin.tar.gz` | the app for macOS, Intel |
| `hefest-app-x86_64-pc-windows-msvc.zip` | the app for Windows x64 (and on Arm, emulated) |
| `*.sha256` | the checksum of each archive |
| `install.sh`, `install.ps1` | the install scripts, as of this release |

Each archive holds a `hefest-<target>/` folder with the binary and the README. The install
scripts download `releases/latest/download/hefest-<target>.<ext>`, so the newest release is
what users get. The app's archives hold `Hefest.app` or `Hefest.exe`; `hefest ui`, `hefest update` and the app
itself download them.

## Steps

1. Check that everything passes (see the README's Development section).
2. Set the version in the root `Cargo.toml` (`[workspace.package] version`), then
   `cargo build` so `Cargo.lock` follows. Set the same one in `app/Cargo.toml` and
   run `cargo build` there too. Add the changes to `docs/ROADMAP.md`.
3. Commit, then tag and push:
   ```sh
   git tag v0.2.0
   git push origin main v0.2.0
   ```
4. Watch Actions → Release. The `release` job refuses a tag that does not match the
   version in either `Cargo.toml`. The release notes are generated from the commits; edit them on
   GitHub if you like.

**A dry run:** Actions → Release → Run workflow builds and packages every platform (the
archives are kept as workflow artifacts) without publishing anything. Do this before the
first real release.

## Notes

- Linux builds use musl (`musl-tools` on the runner) so SQLite and the tree-sitter
  grammars, which are C, link statically. The default build needs neither OpenSSL nor C++;
  the optional `fastembed` feature would (it is not in releases).
- The arm64 Linux runner (`ubuntu-24.04-arm`) is free for public repositories. For a
  private one, remove that row from the matrix or use a paid runner.
- The Mac app is signed without a certificate, and not notarized. That is enough for how it is
  installed (`curl`, not quarantined).
- Binaries are not code-signed. `curl` downloads are not quarantined on macOS, so the
  install script's binary runs as is; one downloaded with a browser needs
  `xattr -d com.apple.quarantine hefest` first. Windows SmartScreen may ask once.
