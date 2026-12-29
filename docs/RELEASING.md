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

1. Check that everything passes (see [DEVELOPING.md](DEVELOPING.md)). On a Mac or on Linux,
   `scripts/lint_windows.sh` finds what only Windows would complain about.
2. Set the version in the root `Cargo.toml` (`[workspace.package] version`), then
   `cargo build` so `Cargo.lock` follows. Set the same one in `desktop/Cargo.toml` and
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

## From an own server

A version built with `HEFEST_SERVER` (`https://dl.example.com`) and `HEFEST_SERVER_KEYS` (public keys,
separated by commas) looks for the next one there, takes only releases signed with one of those keys,
and sends problem reports there. Without them it uses GitHub, as every version up to 0.10.0 does. In
the workflow both come from the repository's variables (Settings → Secrets and variables → Actions
→ Variables). A development build also reads them from the environment when it runs.

`install.sh` and `install.ps1` have an empty line for the server's address. Publishing to the
server fills it in; in the repository it stays empty.

The server, its keys and the program that publishes to it are kept apart from this repository.

**The Mac's part without GitHub:** `scripts/mac-release.sh <folder>` builds and packs the program and the
app for both kinds of Mac, on your own Mac or at Codemagic (`codemagic.yaml`, not tried yet).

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
