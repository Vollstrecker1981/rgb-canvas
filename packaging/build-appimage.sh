#!/bin/sh
# Baut aus dem fertigen Release-Programm ein AppImage.
# Aufruf im Projektordner: packaging/build-appimage.sh <Pfad zu appimagetool>
set -eu
tool=$1
dir=target/AppDir
rm -rf "$dir"
mkdir -p "$dir/usr/bin" "$dir/usr/share/licenses/rgb-canvas"
cp target/release/rgb-canvas "$dir/usr/bin/"
cp packaging/rgb-canvas.desktop packaging/rgb-canvas.svg "$dir/"
cp ui/fonts/OFL.txt "$dir/usr/share/licenses/rgb-canvas/"
ln -s usr/bin/rgb-canvas "$dir/AppRun"
ARCH=x86_64 "$tool" --appimage-extract-and-run "$dir" target/rgb-canvas-x86_64.AppImage
