#!/usr/bin/env bash
# Populate the platform npm packages from jcode release tarballs.
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "usage: $0 <release-assets-directory>" >&2
  exit 2
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
assets="$(cd "$1" && pwd)"

prepare() {
  local package="$1" archive="$2" archived_binary="$3" installed_binary="$4"
  local package_dir="$repo_root/sdk/npm/$package"
  rm -rf "$package_dir/bin"
  mkdir -p "$package_dir/bin"
  tar -xzf "$assets/$archive" -C "$package_dir/bin"
  mv "$package_dir/bin/$archived_binary" "$package_dir/bin/$installed_binary"
  chmod +x "$package_dir/bin/$installed_binary"
}

# The CLI has no `api-bridge` subcommand on Windows, so the SDK's launch() runs
# this standalone bridge beside jcode.exe. A win32 package without it fails every
# launch, so a missing archive stops the script rather than publishing one.
prepare_bridge() {
  local package="$1" archive="$2" archived_binary="$3"
  local bin_dir="$repo_root/sdk/npm/$package/bin"
  tar -xzf "$assets/$archive" -C "$bin_dir"
  mv "$bin_dir/$archived_binary" "$bin_dir/jcode-harness-api-bridge.exe"
}

prepare linux-x64 jcode-linux-x86_64.tar.gz jcode-linux-x86_64 jcode
prepare linux-arm64 jcode-linux-aarch64.tar.gz jcode-linux-aarch64 jcode
prepare darwin-x64 jcode-macos-x86_64.tar.gz jcode-macos-x86_64 jcode
prepare darwin-arm64 jcode-macos-aarch64.tar.gz jcode-macos-aarch64 jcode
prepare win32-x64 jcode-windows-x86_64.tar.gz jcode-windows-x86_64.exe jcode.exe
prepare win32-arm64 jcode-windows-aarch64.tar.gz jcode-windows-aarch64.exe jcode.exe
prepare_bridge win32-x64 jcode-harness-api-bridge-windows-x86_64.tar.gz jcode-harness-api-bridge-windows-x86_64.exe
prepare_bridge win32-arm64 jcode-harness-api-bridge-windows-aarch64.tar.gz jcode-harness-api-bridge-windows-aarch64.exe
