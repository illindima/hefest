#!/bin/zsh
# Makes the app's icons from assets/app/app-icon.svg: Hefest.icns for macOS and
# Hefest.ico for Windows. Run it after changing that.
set -e
cd ${0:h:h}/assets/app
work=$(mktemp -d)
mkdir $work/Hefest.iconset
sips -s format png app-icon.svg --out $work/full.png >/dev/null
# No 16 and 32: macOS does not see the plate in ones that small and frames them in grey. It
# makes them from the larger ones instead.
for size in 128 256 512; do
  sips -z $size $size $work/full.png --out $work/Hefest.iconset/icon_${size}x$size.png >/dev/null
  sips -z $((size * 2)) $((size * 2)) $work/full.png \
    --out $work/Hefest.iconset/icon_${size}x$size@2x.png >/dev/null
done
iconutil --convert icns --output Hefest.icns $work/Hefest.iconset
# The plate has the margin macOS wants around it, 100 of 1024 on each side. Windows wants none:
# with it the icon is smaller than all others in the taskbar.
sips -c 824 824 $work/full.png --out $work/plate.png >/dev/null
# 16, 24, 32, 48 and 256, and what they become on displays at 125, 150 and 200 %.
sizes=(16 20 24 30 32 36 40 48 60 64 72 96 128 256)
for size in $sizes; do
  sips -z $size $size $work/plate.png --out $work/$size.png >/dev/null
done
# An .ico is a list of pictures: a header, an entry for each, then the PNG files as they are.
/usr/bin/python3 -I - $work Hefest.ico $sizes <<'P'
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
echo "Made Hefest.icns and Hefest.ico in $PWD"
