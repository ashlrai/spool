#!/bin/sh
# Install the newest Spool command line, or update it:
#
#   curl -fsSL https://spoolsf.com/install.sh | sh
#
# The same with the app:
#
#   curl -fsSL https://spoolsf.com/install.sh | sh -s -- --app
#
# It compares each file with the checksum of its release. The command line goes to
# ~/.local/bin, or to SPOOL_INSTALL_DIR, and the Mac app to ~/Applications. On Debian
# and Ubuntu the app is a package, and the system asks for your password. It changes
# nothing else, and nothing at all when the newest one, or a newer one, is already there.
# To check who built a file, see
# https://github.com/ashlrai/spool/blob/main/docs/releases.md
set -eu

stop() {
  echo "$1" >&2
  exit 1
}

# Download a file of the release and compare it with the checksum named there.
fetch() {
  curl -fsSL --retry 3 -o "$1" "$from/download/$tag/$1" || stop "The download failed. Try again."
  [ "$($sum <"$1")" = "$(sed -n "s/ [ *]$1\$//p" SHA256SUMS)  -" ] ||
    stop "The download does not match its checksum. It was not installed."
}

# What a line that was ended by force left there, once it is a day old.
tidy() {
  find "$1" -maxdepth 1 -name '.spool-new-*' -mtime +0 -exec rm -rf {} + 2>/dev/null || true
}

# Whether that version is higher than the release. For some minutes after a release, some
# of GitHub's servers still name the one before it.
newer() {
  case $1 in "" | *[!0-9.]*) return 1 ;; esac
  [ "$1" != "$version" ] &&
    [ "$(printf '%s\n' "$1" "$version" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)" = "$1" ]
}

# The new app is complete and has run before the old one goes, and the old one comes
# back if the new one cannot take its place.
mac_app() {
  mkdir -p "${place%/*}"
  new=$(mktemp -d "${place%/*}/.spool-new-XXXXXX")
  trap '[ -e "$place" ] || ! [ -e "$new/old" ] || mv "$new/old" "$place"; rm -rf "$room" "$new"' EXIT
  ditto -x -k "$name" "$new"
  "$new/Spool.app/Contents/MacOS/spool" --version >/dev/null 2>&1 || stop "This system cannot run the app. $build"
  if [ -e "$place" ]; then mv "$place" "$new/old"; fi
  mv "$new/Spool.app" "$place"
}

# The system asks for the password in this terminal, or without one in a window.
linux_app() {
  if [ "$(id -u)" = 0 ]; then
    as=
  elif sudo -n true 2>/dev/null || { [ -t 2 ] && command -v sudo >/dev/null; }; then
    as=sudo
  else
    as=pkexec
  fi
  chmod 755 "$room" # apt reads the package as another user.
  $as apt-get install -y "$room/$name" ||
    stop "The system did not install the app. If it could not ask for your password, use a terminal."
}

# Without Apple's developer tools, the python3 of a Mac opens a window that offers them.
python() {
  found=$(command -v python3) || return 1
  if [ "$found" = /usr/bin/python3 ] && [ "$(uname -s)" = Darwin ]; then
    xcode-select --print-path >/dev/null 2>&1 || return 1
  fi
  "$found" -I -S -c 'import sys; sys.exit(sys.version_info < (3, 9))'
}

# How each new terminal finds it, for the shell of this person. A Mac starts a login shell in each,
# and bash reads only the first of three files then.
path() {
  line="export PATH=\"$to:\$PATH\""
  shell=${SHELL:-}
  case ${shell##*/} in
    fish) line="fish_add_path \"$to\"" profile= ;;
    zsh) profile=.zshrc ;;
    bash)
      profile=.bashrc
      if [ "$(uname -s)" = Darwin ]; then
        profile=.bash_profile
        for each in .profile .bash_login .bash_profile; do
          if [ -e "$HOME/$each" ]; then profile=$each; fi
        done
      fi
      ;;
    *) profile=.profile ;;
  esac
  if [ -z "$profile" ]; then
    echo "Add it to your path: $line"
    return
  fi
  echo "Add it to your path for each new terminal: echo '$line' >> ~/$profile"
  echo "In this one: $line"
}

main() {
  from=${SPOOL_RELEASES:-https://github.com/ashlrai/spool/releases}
  build='Build it from source instead: https://github.com/ashlrai/spool#install'
  app=${1-}
  case $app in
    "" | --app) ;;
    *) stop "The only option is --app, which also installs the app." ;;
  esac

  case "$(uname -s) $(uname -m)" in
    "Darwin arm64") system=aarch64-apple-darwin ;;
    "Darwin x86_64")
      system=x86_64-apple-darwin
      # A shell made for Intel says this on Apple silicon, too.
      if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then system=aarch64-apple-darwin; fi
      ;;
    # Linux CLI files are static; keep the filenames older installers know.
    "Linux x86_64") system=x86_64-unknown-linux-gnu ;;
    "Linux aarch64" | "Linux arm64") system=aarch64-unknown-linux-gnu ;;
    *) stop "There is no download for $(uname -s) on $(uname -m). $build" ;;
  esac

  case "$app $system" in
    --app*linux*) command -v apt-get >/dev/null ||
      stop "On Linux the app is a package for Debian and Ubuntu. Without --app you get the command line." ;;
  esac

  if command -v sha256sum >/dev/null; then
    sum=sha256sum
  elif command -v shasum >/dev/null; then
    sum="shasum -a 256"
  else
    stop "Need sha256sum or shasum to check the download."
  fi

  to=${SPOOL_INSTALL_DIR:-$HOME/.local/bin}
  mkdir -p "$to"
  to=$(cd "$to" && pwd)
  [ ! -d "$to/spool" ] || stop "$to/spool is a folder, so Spool cannot go there. Name another folder in SPOOL_INSTALL_DIR."
  tidy "$to"
  new=
  room=$(mktemp -d)
  trap 'rm -rf "$room" ${new:+"$new"}' EXIT
  # At Ctrl-C, the sh of Debian and Ubuntu does the line above only if it ends by itself.
  trap 'exit 1' HUP INT TERM
  here=$PWD
  cd "$room"
  curl -fsSL --retry 3 -o SHA256SUMS "$from/latest/download/SHA256SUMS" ||
    stop "Cannot read the newest release. Try again later, or see $from"
  grep -q '^[0-9a-f]\{64\} ' SHA256SUMS ||
    stop "Cannot read the newest release. Something else answered, such as the sign-in page of this network. See $from"
  name=$(sed -n "s/^[0-9a-f]* [ *]\(spool-v[0-9.]*-$system\)\$/\1/p" SHA256SUMS)
  [ -n "$name" ] || stop "The newest release has no file for $system. $build"
  tag=${name#spool-}
  tag=${tag%"-$system"}
  version=${tag#v}
  asset=$name
  case $system in
    *-unknown-linux-gnu)
      compressed=$name.gz
      if command -v gzip >/dev/null 2>&1 && grep -qF "  $compressed" SHA256SUMS; then asset=$compressed; fi
      ;;
  esac
  has=$("$to/spool" --version 2>/dev/null || true)
  has=${has#spool }
  if [ -x "$to/spool" ] && [ "$($sum <"$to/spool")" = "$(sed -n "s/ [ *]$name\$//p" SHA256SUMS)  -" ]; then
    echo "Spool $version is already here: $to/spool"
  elif newer "$has"; then
    echo "Spool $has is already here, newer than $version, which GitHub names now: $to/spool"
  else
    echo "Downloading Spool $version"
    fetch "$asset"
    if [ "$asset" != "$name" ]; then
      gzip -dc "$asset" > "$name" || stop "The download could not be unpacked. It was not installed."
      [ "$($sum <"$name")" = "$(sed -n "s/ [ *]$name\$//p" SHA256SUMS)  -" ] ||
        stop "The unpacked download does not match its checksum. It was not installed."
    fi
    # Tried beside its place, as some systems run nothing from the folder for temporary files.
    # Moved there in one step, so a Spool that runs is never half replaced.
    new=$to/.spool-new-$$
    cp "$name" "$new" || stop "Cannot write to $to. It was not installed."
    chmod +x "$new"
    "$new" --version >/dev/null 2>&1 || stop "This system cannot run the download. $build"
    mv -f "$new" "$to/spool"
    echo "It is here: $to/spool"
  fi
  first=$(command -v spool || true)
  if [ -z "$first" ]; then
    path
  elif ! [ "$first" -ef "$to/spool" ]; then
    echo "Another one comes first in your path: $first"
    path
  fi

  if [ -n "$app" ]; then
    case $system in
      *darwin)
        name=Spool-$tag-$system.app.zip
        place=$HOME/Applications/Spool.app
        # A line that was ended by force can have left the app aside.
        for old in "${place%/*}"/.spool-new-*/old; do
          if [ -e "$old" ] && ! [ -e "$place" ]; then mv "$old" "$place"; fi
        done
        tidy "${place%/*}"
        has=$("$place/Contents/MacOS/spool" --version 2>/dev/null || true)
        ;;
      *)
        name=Spool-$tag-$system.deb
        place='Spool, in the menu of your apps'
        # shellcheck disable=SC2016 # dpkg fills this in.
        has=$(dpkg-query -W -f '${Package} ${Version} ${db:Status-Status}' spool 2>/dev/null || true)
        ;;
    esac
    has=${has#spool }
    has=${has% installed}
    # One that came along from a Mac with another chip still names that chip, and is not updated.
    updates=$HOME/.local/share/spool/updates/desktop/state.json
    if [ "$has" = "$version" ] || newer "$has"; then
      echo "The app $has is already here: $place"
    elif pgrep -u "$(id -u)" -x spool-desktop >/dev/null 2>&1; then
      stop "The app is running. Quit Spool, then run this line again."
    elif [ -e "$place" ] && ! [ -e "$HOME/.local/share/spool/updates/off" ] && [ "${DISABLE_UPDATES:-}" != 1 ] &&
      grep -qs '"installed":{' "$updates" && grep -qs "\"target\":\"$system\"" "$updates"; then
      stop "Spool keeps this app up to date itself. See https://spoolsf.com/docs/releases"
    else
      echo "Downloading the app $version"
      fetch "$name"
      case $system in *darwin) mac_app ;; *) linux_app ;; esac
      echo "The app is here: $place"
    fi
    # People drag what they download there, and would go on opening that one.
    other=/Applications/Spool.app
    if [ -e "$other" ] && ! [ "$other" -ef "$place" ]; then
      echo "Another one is at $other. This line does not update it, so delete it."
    fi
  fi
  if python; then
    # The demo will run where the person started, outside the download folder.
    demo=spool-demo
    n=1
    while [ -L "$here/$demo" ] || [ -e "$here/$demo" ]; do
      n=$((n + 1))
      demo=spool-demo-$n
    done
    echo "See it work, without an account: spool up $demo"
  else
    echo "Spool is installed. Install Python 3.9 or newer before running the demo or the adapters."
  fi
}

# Last, so that half a download of this script does nothing.
main "$@"
