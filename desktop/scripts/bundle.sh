#!/bin/zsh
# Builds desktop/target/Hefest.app, signed without a certificate.
#
#   bundle.sh                     for this Mac
#   bundle.sh --install           and puts it in ~/Applications, where `hefest ui` finds it
#   bundle.sh --target <triple>   for another kind of Mac
set -e
cd ${0:h:h}
install= target=
while (( $# )); do
  case $1 in
    --install) install=1 ;;
    --target) target=${2:?--target needs a triple}; shift ;;
    *) echo "bundle.sh: unknown argument $1" >&2; exit 1 ;;
  esac
  shift
done
cargo build --release --locked ${target:+--target=$target}
version=$(grep -m1 '^version = ' Cargo.toml | cut -d'"' -f2)
app=target/Hefest.app
rm -rf $app
mkdir -p $app/Contents/MacOS
cp target/${target:+$target/}release/hefest-app $app/Contents/MacOS/Hefest
mkdir $app/Contents/Resources
cp assets/app/Hefest.icns $app/Contents/Resources/
cat > $app/Contents/Info.plist <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Hefest</string>
  <key>CFBundleExecutable</key><string>Hefest</string>
  <key>CFBundleIconFile</key><string>Hefest</string>
  <key>CFBundleIdentifier</key><string>dev.hefest.app</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>An agent in Hefest wants to hear you. Hefest itself does not listen.</string>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Folder or text file</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>None</string>
      <key>LSItemContentTypes</key>
      <array><string>public.folder</string><string>public.text</string></array>
    </dict>
  </array>
</dict>
</plist>
P
codesign --force --sign - $app
echo "Built $PWD/$app"
if [[ -n $install ]]; then
  to=$HOME/Applications/Hefest.app
  mkdir -p ${to:h}
  # Copied beside it first, so there is never half an app.
  new=$(mktemp -d ${to:h}/.hefest-new-XXXXXX)
  ditto $app $new/Hefest.app
  [[ -e $to ]] && mv $to $new/old.app
  mv $new/Hefest.app $to
  rm -rf $new
  echo "Installed $to; open it with: hefest ui"
fi
