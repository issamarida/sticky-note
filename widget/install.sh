#!/bin/sh
# Builds sticky-note and installs the KDE Plasma widget for this user. No sudo needed.
#   program: ~/.local/bin/sticky-note (the widget runs it to read and save notes)
#   widget:  ~/.local/share/plasma/plasmoids/io.github.issamarida.stickynote
# Run it again after pulling to update both.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
cargo=$(command -v cargo || echo "$HOME/.cargo/bin/cargo")

"$cargo" build --release --manifest-path "$repo/Cargo.toml"
mkdir -p "$HOME/.local/bin"
install -m 755 "$repo/target/release/sticky-note" "$HOME/.local/bin/sticky-note"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp -r "$repo/widget/package" "$stage/package"
mkdir -p "$stage/package/contents/fonts"
cp "$repo/assets/fonts/Inter-Regular.ttf" "$repo/assets/fonts/Inter-LICENSE.txt" "$stage/package/contents/fonts/"

id=io.github.issamarida.stickynote
if kpackagetool6 --type Plasma/Applet --show "$id" >/dev/null 2>&1; then
    kpackagetool6 --type Plasma/Applet --upgrade "$stage/package"
    echo "Widget updated. Restart Plasma to load the new version: systemctl --user restart plasma-plasmashell"
else
    kpackagetool6 --type Plasma/Applet --install "$stage/package"
    echo "Widget installed. Right-click the desktop, choose Add Widgets, and search for Sticky Note."
fi
