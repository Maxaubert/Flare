#!/bin/sh
# Builds the Session bridge plugin for the Mac: a folder and a zip to install in Flare (Settings, Plugins, Install from
# file). It installs nothing and starts nothing. Usage: sh crates/flare-session-bridge/pack.sh [<out folder>]
# It builds into CARGO_TARGET_DIR when set (Flare's shared target), else the checkout's target. The zip holds
# plugin.macos.json as plugin.json and the Mac program; Flare makes the program 0755 on install (rule 1059).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
cargo build --release -p flare-session-bridge --manifest-path "$root/Cargo.toml"
target=${CARGO_TARGET_DIR:-$root/target}
bin="$target/release/flare-session-bridge"
out=${1:-$target/session-bridge-plugin}
folder="$out/session-bridge"
mkdir -p "$folder"
cp "$here/plugin/plugin.macos.json" "$folder/plugin.json"
cp "$bin" "$folder/flare-session-bridge"
chmod 0755 "$folder/flare-session-bridge"
zip="$out/session-bridge.zip"
rm -f "$zip"
(cd "$folder" && /usr/bin/ditto -c -k --norsrc --noextattr --noqtn . "$zip")
echo "Plugin folder: $folder"
echo "Plugin zip:    $zip"
