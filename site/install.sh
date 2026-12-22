#!/bin/sh
# Install the newest Spool command line, or update it:
#
#   curl -fsSL https://spool.ashlr.ai/install.sh | sh
#
# It downloads one file, compares it with the checksum of its release and puts it
# in ~/.local/bin, or in SPOOL_INSTALL_DIR. It changes nothing else, and nothing at
# all when the newest one is already there.
# To check who built a file, see
# https://github.com/ashlrai/spool/blob/main/docs/releases.md
set -eu

stop() {
  echo "$1" >&2
  exit 1
}

main() {
  from=${SPOOL_RELEASES:-https://github.com/ashlrai/spool/releases}
  build='Build it from source instead: https://github.com/ashlrai/spool#install'
  to=${SPOOL_INSTALL_DIR:-$HOME/.local/bin}
  mkdir -p "$to"
  to=$(cd "$to" && pwd)

  case "$(uname -s) $(uname -m)" in
    "Darwin arm64") system=aarch64-apple-darwin ;;
    "Darwin x86_64")
      system=x86_64-apple-darwin
      # A shell made for Intel says this on Apple silicon, too.
      if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then system=aarch64-apple-darwin; fi
      ;;
    "Linux x86_64") system=x86_64-unknown-linux-gnu ;;
    "Linux aarch64" | "Linux arm64") system=aarch64-unknown-linux-gnu ;;
    *) stop "There is no download for $(uname -s) on $(uname -m). $build" ;;
  esac

  room=$(mktemp -d)
  trap 'rm -rf "$room"' EXIT
  cd "$room"
  curl -fsSL -o SHA256SUMS "$from/latest/download/SHA256SUMS" ||
    stop "Cannot read the newest release. Try again later, or see $from"
  name=$(sed -n "s/^[0-9a-f]* [ *]\(spool-v[0-9.]*-$system\)\$/\1/p" SHA256SUMS)
  [ -n "$name" ] || stop "The newest release has no file for $system. $build"
  tag=${name#spool-}
  tag=${tag%"-$system"}
  if command -v sha256sum >/dev/null; then sum=sha256sum; else sum="shasum -a 256"; fi
  wanted=$(sed -n "s/ [ *]$name\$//p" SHA256SUMS)
  if [ -x "$to/spool" ] && [ "$($sum <"$to/spool")" = "$wanted  -" ]; then
    echo "Spool ${tag#v} is already here: $to/spool"
  else
    echo "Downloading Spool ${tag#v}"
    curl -fsSL -o "$name" "$from/download/$tag/$name" || stop "The download failed. Try again."
    [ "$($sum <"$name")" = "$wanted  -" ] ||
      stop "The download does not match its checksum. Nothing was installed."
    chmod +x "$name"
    "./$name" --version >/dev/null 2>&1 || stop "This system cannot run the download. $build"

    # Moved into place in one step, so a Spool that runs is never half replaced.
    cp "$name" "$to/.spool-new"
    mv -f "$to/.spool-new" "$to/spool"
    echo "It is here: $to/spool"
  fi
  first=$(command -v spool || true)
  if [ -z "$first" ]; then
    echo "Add it to your path: export PATH=\"$to:\$PATH\""
  elif ! [ "$first" -ef "$to/spool" ]; then
    echo "Another one comes first in your path: $first"
  fi
  echo "See it work, without an account: spool up spool-demo"
}

# Last, so that half a download of this script does nothing.
main
