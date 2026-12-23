#!/bin/zsh
# Makes the app's icons from assets/app-icon.svg: assets/Hefest.icns for macOS and
# assets/Hefest.ico for Windows. Run it after changing that.
set -e
cd ${0:h}
work=$(mktemp -d)
mkdir $work/Hefest.iconset
sips -s format png assets/app-icon.svg --out $work/full.png >/dev/null
# No 16 and 32: macOS does not see the plate in ones that small and frames them in grey. It
# makes them from the larger ones instead.
for size in 128 256 512; do
  sips -z $size $size $work/full.png --out $work/Hefest.iconset/icon_${size}x$size.png >/dev/null
  sips -z $((size * 2)) $((size * 2)) $work/full.png \
    --out $work/Hefest.iconset/icon_${size}x$size@2x.png >/dev/null
done
iconutil --convert icns --output assets/Hefest.icns $work/Hefest.iconset
sizes=(16 24 32 48 64 256)
for size in $sizes; do
  sips -z $size $size $work/full.png --out $work/$size.png >/dev/null
done
# An .ico is a list of pictures: a header, an entry for each, then the PNG files as they are.
/usr/bin/python3 -I - $work assets/Hefest.ico $sizes <<'P'
import struct, sys
work, out, *sizes = sys.argv[1:]
pictures = [open(f"{work}/{s}.png", "rb").read() for s in sizes]
head, at = struct.pack("<3H", 0, 1, len(sizes)), 6 + 16 * len(sizes)
for size, picture in zip(map(int, sizes), pictures):
    head += struct.pack("<4B2H2I", size % 256, size % 256, 0, 0, 1, 32, len(picture), at)
    at += len(picture)
open(out, "wb").write(head + b"".join(pictures))
P
rm -rf ${work:?}
echo "Made Hefest.icns and Hefest.ico in $PWD/assets"
