#!/bin/zsh
# Builds the Mac's part of a release into a folder: the program and the app, each with its
# checksum, named as the installers expect them.
#
#   scripts/mac-release.sh <folder>                          for both kinds of Mac
#   scripts/mac-release.sh <folder> aarch64-apple-darwin     for one of them
#
# HEFEST_SERVER and HEFEST_SERVER_KEYS say where this version looks for the next one; not set, it
# asks GitHub. See docs/RELEASING.md.
set -e
root=${0:A:h:h}
[[ -n $1 ]] || { echo "usage: mac-release.sh <folder> [target…]" >&2; exit 2; }
mkdir -p $1
out=${1:A}
shift
targets=($@)
(( $#targets )) || targets=(aarch64-apple-darwin x86_64-apple-darwin)
if [[ -n $HEFEST_SERVER && -z $HEFEST_SERVER_KEYS ]]; then
  echo "HEFEST_SERVER is set without HEFEST_SERVER_KEYS: this version would refuse every update" >&2
  exit 2
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

pack() { # <archive> <folder> <what>
  COPYFILE_DISABLE=1 tar -czf $out/$1 -C $2 $3
  (cd $out && shasum -a 256 $1 > $1.sha256 && cat $1.sha256)
}

for target in $targets; do
  (cd $root && rustup target add $target && cargo build --release --locked -p hefest --target $target)
  (cd $root/desktop && rustup target add $target && scripts/bundle.sh --target $target)
  bin=$root/target/$target/release/hefest
  cpu=${target%%-*}
  lipo -archs $bin | grep -qx ${cpu/aarch64/arm64}
  codesign --verify --deep --strict $root/desktop/target/Hefest.app
  name=hefest-$target
  mkdir $work/$name
  cp $bin $root/README.md $root/LICENSE $work/$name/
  pack $name.tar.gz $work $name
  pack hefest-app-$target.tar.gz $root/desktop/target Hefest.app
done
