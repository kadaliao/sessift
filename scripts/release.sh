#!/bin/bash
# 编译发版用的文件，放到 target/dist/：
#
#   sessift-v<版本>-aarch64-apple-darwin.tar.gz   命令行（Homebrew 的 sessift）
#   Sessift-<版本>.dmg                            桌面 App（Homebrew 的 sessift-gui）
#   各自的 .sha256
#
#   NOTARY_PROFILE=<配置名> scripts/release.sh
#
# App 用钥匙串里第一个 Developer ID Application 证书签名（SIGN_IDENTITY 可以指定别的），
# 没有证书时只做 ad-hoc 签名。NOTARY_PROFILE 是 `xcrun notarytool store-credentials` 存下的
# 配置名，不给就不公证：没公证的 App 别人下载后打不开。公证要联网，每次几分钟。配置存在
# 单独的钥匙串文件里时，用 NOTARY_KEYCHAIN=<路径> 指出来（要先解锁）。
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
TARGET=aarch64-apple-darwin
if [ "$(uname -sm)" != "Darwin arm64" ]; then
  echo "只能在 Apple Silicon 的 Mac 上打包" >&2
  exit 1
fi
VERSION=$(cargo pkgid -p sessift | sed 's/.*[#@]//')
OUT=target/dist
STAGE=$OUT/stage
rm -rf "$OUT"
mkdir -p "$STAGE"

echo "▸ 编译 $VERSION"
# 标准库和依赖的源码路径会编进二进制，把家目录换掉。RUSTFLAGS 一变就整个重编，
# 所以用单独的目录，不冲掉平时的编译缓存。
export CARGO_TARGET_DIR=$ROOT/target/dist-build
export RUSTFLAGS="--remap-path-prefix=$HOME=~ --remap-path-prefix=$ROOT=sessift"
cargo build --release --locked -p sessift -p sessift-gui
BIN=$CARGO_TARGET_DIR/release
for exe in sessift sessift-gui; do
  leaks=$(strings "$BIN/$exe" | grep -c "$HOME" || true)
  if [ "$leaks" != 0 ]; then
    echo "$exe 里还有 $leaks 处家目录路径" >&2
    exit 1
  fi
done

echo "▸ 命令行"
TAR=sessift-v$VERSION-$TARGET.tar.gz
cp "$BIN/sessift" README.md "$STAGE/"
# 不记文件主人的用户名，也不带 macOS 的 ._ 附加文件。
COPYFILE_DISABLE=1 tar -czf "$OUT/$TAR" -C "$STAGE" --uid 0 --gid 0 --numeric-owner sessift README.md
rm "$STAGE/sessift" "$STAGE/README.md"

echo "▸ App"
APP=$STAGE/Sessift.app
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN/sessift-gui" "$APP/Contents/MacOS/"
cp gui/macos/AppIcon.icns "$APP/Contents/Resources/"
sed "s/@VERSION@/$VERSION/g" gui/macos/Info.plist >"$APP/Contents/Info.plist"
plutil -lint -s "$APP/Contents/Info.plist"
IDENTITY=${SIGN_IDENTITY:-$(security find-identity -v -p codesigning |
  sed -nE '/Developer ID Application/{s/.*"(Developer ID Application: [^"]+)".*/\1/p;q;}')}
if [ -n "$IDENTITY" ]; then
  codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP"
else
  echo "  没有 Developer ID 证书，只做 ad-hoc 签名"
  codesign --force --sign - "$APP"
fi
codesign --verify --strict "$APP"
if [ -n "${NOTARY_PROFILE:-}" ]; then
  echo "▸ 公证 App"
  ditto -c -k --keepParent "$APP" "$OUT/notarize.zip"
  xcrun notarytool submit "$OUT/notarize.zip" --keychain-profile "$NOTARY_PROFILE" ${NOTARY_KEYCHAIN:+--keychain "$NOTARY_KEYCHAIN"} --wait
  xcrun stapler staple "$APP"
  spctl --assess --type execute "$APP"
  rm "$OUT/notarize.zip"
fi

echo "▸ 磁盘映像"
# 打开后 App 旁边有「应用程序」的替身，拖过去就装好了。
DMG=Sessift-$VERSION.dmg
mkdir "$STAGE/dmg"
ditto "$APP" "$STAGE/dmg/Sessift.app"
ln -s /Applications "$STAGE/dmg/Applications"
hdiutil create -quiet -volname "Sessift $VERSION" -srcfolder "$STAGE/dmg" -fs APFS -format ULFO -ov "$OUT/$DMG"
if [ -n "$IDENTITY" ]; then
  codesign --sign "$IDENTITY" --timestamp "$OUT/$DMG"
fi
if [ -n "${NOTARY_PROFILE:-}" ]; then
  echo "▸ 公证磁盘映像"
  xcrun notarytool submit "$OUT/$DMG" --keychain-profile "$NOTARY_PROFILE" ${NOTARY_KEYCHAIN:+--keychain "$NOTARY_KEYCHAIN"} --wait
  xcrun stapler staple "$OUT/$DMG"
  spctl --assess --type open --context context:primary-signature "$OUT/$DMG"
fi

# 只留发布用的文件：散落的 App 副本会出现在聚焦和「打开方式」里。
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$LSREGISTER" -u "$APP" "$STAGE/dmg/Sessift.app" 2>/dev/null || true
rm -rf "$STAGE"
(cd "$OUT" && for f in "$TAR" "$DMG"; do shasum -a 256 "$f" >"$f.sha256"; done)
echo "▸ 完成"
ls -lh "$OUT"
