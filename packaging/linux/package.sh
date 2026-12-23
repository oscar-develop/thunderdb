#!/usr/bin/env bash
# Packages an already built thunderdb for Linux: AppImage, .deb and .tar.gz.
# Used by the release workflow, and can be run by hand:
#
#   packaging/linux/package.sh x64 target/release/thunderdb dist
#
# Needs dpkg-deb, curl, file and desktop-file-validate (desktop-file-utils).
# File names carry no version, so that the links
# releases/latest/download/<file> always work.
set -euo pipefail

app=ThunderDB
bin=thunderdb
summary="Fast native database client"
description="One app for Redis, PostgreSQL and MongoDB, with a query editor, data editing and exports."
categories="Development;Database;"
keywords="database;sql;postgresql;redis;mongodb;"
extra_depends=""
exec_args=""

arch=${1:?usage: package.sh x64|arm64 <binary> [out dir]}
exe=$(realpath "${2:?missing binary}")
out=${3:-dist}
case $arch in
  x64) deb_arch=amd64 image_arch=x86_64 ;;
  arm64) deb_arch=arm64 image_arch=aarch64 ;;
  *) echo "unknown architecture: $arch" >&2; exit 1 ;;
esac

root=$(cd "$(dirname "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
mkdir -p "$out"
out=$(realpath "$out")
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
echo "$app $version ($arch) from $exe"

desktop="$stage/$bin.desktop"
cat > "$desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=$app
GenericName=$summary
Comment=$description
Exec=$bin $exec_args
Icon=$bin
Terminal=false
Categories=$categories
Keywords=$keywords
StartupWMClass=$bin
DESKTOP
sed -i -e '/^$/d' -e 's/ *$//' "$desktop"
desktop-file-validate "$desktop"

# The files under /usr, the same for the .deb and the AppImage.
install_tree() {
  install -Dm755 "$exe" "$1/usr/bin/$bin"
  install -Dm644 "$desktop" "$1/usr/share/applications/$bin.desktop"
  install -Dm644 "$root/assets/brand/icon-256.png" "$1/usr/share/icons/hicolor/256x256/apps/$bin.png"
  install -Dm644 "$root/LICENSE-MIT" "$1/usr/share/doc/$bin/LICENSE-MIT"
  install -Dm644 "$root/LICENSE-APACHE" "$1/usr/share/doc/$bin/LICENSE-APACHE"
}

# .deb. The window libraries are opened at run time, so ldd doesn't list them: they are written
# here by hand. The secret service (saved passwords) and the portal (file dialogs) are only
# recommended because KDE and GNOME bring their own.
deb="$stage/deb"
install_tree "$deb"
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: $bin
Version: $version
Architecture: $deb_arch
Maintainer: Thundercode <oscar@thundercode.es>
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libgl1, libegl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-egl1$extra_depends
Recommends: zenity | xdg-desktop-portal-gtk | xdg-desktop-portal-gnome | xdg-desktop-portal-kde, gnome-keyring | kwalletmanager
Section: devel
Priority: optional
Homepage: https://thundercode.es/$bin
Description: $summary
 $description
CONTROL
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/$app-linux-$arch.deb" > /dev/null

# .tar.gz: the executable with its icon and menu entry, to put wherever one wants.
tarball="$stage/tar/$app"
mkdir -p "$tarball"
install -m755 "$exe" "$tarball/$bin"
install -m644 "$desktop" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$tarball"
install -m644 "$root/assets/brand/icon-256.png" "$tarball/$bin.png"
tar -C "$stage/tar" --owner=0 --group=0 -czf "$out/$app-linux-$arch.tar.gz" "$app"

# AppImage. The tool and the runtime are pinned by their SHA-256: if upstream republishes them,
# this fails instead of packaging something nobody has looked at.
tool_sha=e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03
[ "$(uname -m)" = aarch64 ] && tool_sha=d6a061996de690434996c2a523eafedd0a23780aaf02d69ce364537e71607e94
case $image_arch in
  x86_64) runtime_sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
  aarch64) runtime_sha=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
esac
fetch() {
  curl -fsSL --retry 3 -o "$2" "$1"
  echo "$3  $2" | sha256sum --check --quiet
}
fetch "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$(uname -m).AppImage" "$stage/appimagetool" "$tool_sha"
fetch "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$image_arch" "$stage/runtime" "$runtime_sha"
chmod +x "$stage/appimagetool"
appdir="$stage/AppDir"
install_tree "$appdir"
cp "$desktop" "$appdir/$bin.desktop"
cp "$root/assets/brand/icon-256.png" "$appdir/$bin.png"
ln -s "usr/bin/$bin" "$appdir/AppRun"
# --appimage-extract-and-run: the runners have no FUSE.
ARCH=$image_arch "$stage/appimagetool" --appimage-extract-and-run --no-appstream \
  --runtime-file "$stage/runtime" "$appdir" "$out/$app-linux-$arch.AppImage" > /dev/null
chmod +x "$out/$app-linux-$arch.AppImage"

ls -lh "$out" | grep -- "-linux-$arch"
