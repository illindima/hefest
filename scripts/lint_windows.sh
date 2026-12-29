#!/bin/sh
# Lints the whole main workspace for Windows, on a Mac or on Linux: what only Windows compiles, or
# what only the others use, is found before CI does. Nothing is linked, so C code needs no compiler:
# a stand-in writes empty files in its place.
#
#   rustup target add x86_64-pc-windows-msvc
#   scripts/lint_windows.sh
set -eu
cd "$(dirname "$0")/.."
dir="$PWD/target/lint-windows"
mkdir -p "$dir"
cat > "$dir/cc" <<'CC'
#!/bin/sh
# Makes the file it is asked for, with nothing in it.
last=
for a in "$@"; do
    case "$last" in -o | cq | crs | rcs | cqs) : > "$a" ;; esac
    case "$a" in
        -Fo?* | /Fo?*) : > "${a#???}" ;;
        -out:* | /out:* | -OUT:* | /OUT:*) : > "${a#?????}" ;;
    esac
    last=$a
done
CC
chmod +x "$dir/cc"
export CC_x86_64_pc_windows_msvc="$dir/cc" CXX_x86_64_pc_windows_msvc="$dir/cc"
export AR_x86_64_pc_windows_msvc="$dir/cc"
exec cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets --locked "$@" -- -D warnings
