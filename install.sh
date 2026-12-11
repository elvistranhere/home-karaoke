#!/usr/bin/env bash
# Installs home-karaoke on a Mac.
#
#   curl -fsSL https://raw.githubusercontent.com/elvistranhere/home-karaoke/main/install.sh | bash
#
# What it does:
#   1. Installs Homebrew if it is missing (asks first).
#   2. Installs yt-dlp, ffmpeg and mpv with Homebrew.
#   3. Downloads the prebuilt app from the latest GitHub release, or builds
#      it from source with Rust if no release fits.
#   4. Puts `home-karaoke` (and a short `karaoke` alias) on your PATH.
#
# Options (after `bash -s --` when piping, e.g. `| bash -s -- --uninstall`):
#   --uninstall     remove the app (keeps Homebrew and the tools)
#   --from-source   build from source instead of downloading
#   --yes           don't ask; answer yes to everything
#   --no-deps       skip installing yt-dlp, ffmpeg and mpv
#
# Everything runs inside main(), called on the last line, so a download that
# stops halfway runs nothing.

set -euo pipefail

REPO="${KARAOKE_REPO:-elvistranhere/home-karaoke}"
ASSET="home-karaoke-macos-universal.tar.gz"
APP="home-karaoke"

# ----- output -------------------------------------------------------------

if [ -t 1 ]; then
  BOLD=$'\033[1m'; DIM=$'\033[2m'; RED=$'\033[31m'; GREEN=$'\033[32m'
  YELLOW=$'\033[33m'; MAGENTA=$'\033[35m'; RESET=$'\033[0m'
else
  BOLD=""; DIM=""; RED=""; GREEN=""; YELLOW=""; MAGENTA=""; RESET=""
fi

step() { printf '\n%s==>%s %s%s%s\n' "$MAGENTA" "$RESET" "$BOLD" "$*" "$RESET"; }
ok()   { printf '  %s✓%s %s\n' "$GREEN" "$RESET" "$*"; }
note() { printf '  %s%s%s\n' "$DIM" "$*" "$RESET"; }
warn() { printf '  %s!%s %s\n' "$YELLOW" "$RESET" "$*"; }
die()  { printf '\n%s✗ %s%s\n' "$RED" "$*" "$RESET" >&2; exit 1; }

ASSUME_YES=0

# Asks a yes/no question on the terminal, even when this script arrives on
# stdin through a pipe. Defaults to yes.
confirm() {
  [ "$ASSUME_YES" = 1 ] && return 0
  if [ ! -r /dev/tty ]; then
    return 0
  fi
  local answer
  printf '  %s?%s %s [Y/n] ' "$YELLOW" "$RESET" "$1" > /dev/tty
  read -r answer < /dev/tty || answer=""
  case "$answer" in
    [nN]*) return 1 ;;
    *) return 0 ;;
  esac
}

# ----- pieces -------------------------------------------------------------

check_mac() {
  [ "$(uname -s)" = "Darwin" ] || die "home-karaoke runs on macOS only (this is $(uname -s))."
  local version
  version="$(sw_vers -productVersion 2>/dev/null || echo "?")"
  ok "macOS $version on $(uname -m)"
}

load_brew_env() {
  # Homebrew lives in /opt/homebrew on Apple Silicon, /usr/local on Intel.
  if ! command -v brew >/dev/null 2>&1; then
    for b in /opt/homebrew/bin/brew /usr/local/bin/brew; do
      if [ -x "$b" ]; then
        eval "$("$b" shellenv)"
        break
      fi
    done
  fi
  command -v brew >/dev/null 2>&1
}

ensure_brew() {
  step "Homebrew"
  if load_brew_env; then
    ok "found $(brew --version | head -1)"
    return
  fi
  warn "Homebrew is not installed. It installs the tools this app needs."
  confirm "Install Homebrew now? (it asks for your Mac password)" ||
    die "Install Homebrew from https://brew.sh, then run this again."
  /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)" < /dev/tty
  load_brew_env || die "Homebrew did not install. See https://brew.sh."
  ok "installed $(brew --version | head -1)"
  note "New terminal windows find brew automatically once its installer's"
  note "\"Next steps\" are done (it prints two lines to copy)."
}

ensure_tools() {
  step "Tools: yt-dlp (YouTube), ffmpeg (audio), mpv (video)"
  local missing=()
  for tool in yt-dlp ffmpeg mpv; do
    if command -v "$tool" >/dev/null 2>&1; then
      ok "$tool"
    else
      missing+=("$tool")
    fi
  done
  if [ ${#missing[@]} -gt 0 ]; then
    note "Installing ${missing[*]}… (a few minutes the first time)"
    HOMEBREW_NO_ENV_HINTS=1 brew install "${missing[@]}"
    for tool in "${missing[@]}"; do
      if command -v "$tool" >/dev/null 2>&1; then
        ok "$tool"
      else
        die "$tool did not install."
      fi
    done
  fi
  # YouTube changes often; an old yt-dlp is the usual cause of failed downloads.
  if brew outdated --quiet 2>/dev/null | grep -qx "yt-dlp"; then
    note "Updating yt-dlp…"
    HOMEBREW_NO_ENV_HINTS=1 brew upgrade yt-dlp >/dev/null && ok "yt-dlp updated"
  fi
}

bin_dir() {
  if [ -n "${KARAOKE_BIN_DIR:-}" ]; then
    echo "$KARAOKE_BIN_DIR"
  else
    echo "$(brew --prefix)/bin"
  fi
}

# Downloads the prebuilt universal binary into $1. Fails quietly if there is
# no release yet, so the caller can build from source.
download_release() {
  local dest="$1" tmp url sum
  tmp="$(mktemp -d)"
  url="https://github.com/$REPO/releases/latest/download/$ASSET"
  note "Downloading $url"
  if ! curl -fsL --retry 3 -o "$tmp/$ASSET" "$url" 2>/dev/null; then
    rm -rf "$tmp"
    return 1
  fi
  if curl -fsSL --retry 3 -o "$tmp/$ASSET.sha256" "$url.sha256"; then
    sum="$(cut -d' ' -f1 < "$tmp/$ASSET.sha256")"
    if [ "$(shasum -a 256 "$tmp/$ASSET" | cut -d' ' -f1)" != "$sum" ]; then
      rm -rf "$tmp"
      die "The download is damaged (checksum mismatch). Try again."
    fi
    ok "checksum verified"
  fi
  tar -xzf "$tmp/$ASSET" -C "$tmp"
  mv "$tmp/$APP/$APP" "$dest"
  rm -rf "$tmp"
}

# Builds from source into $1: from this folder if the script runs from a
# clone, else from a source download.
build_from_source() {
  local dest="$1" src tmp=""
  if ! command -v cargo >/dev/null 2>&1; then
    note "Building needs Rust; installing it with Homebrew…"
    HOMEBREW_NO_ENV_HINTS=1 brew install rust
  fi
  local here
  here="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" 2>/dev/null && pwd)" || here=""
  if [ -n "$here" ] && [ -f "$here/Cargo.toml" ] && grep -q "name = \"$APP\"" "$here/Cargo.toml"; then
    src="$here"
    note "Building from $src"
  else
    tmp="$(mktemp -d)"
    note "Downloading the source…"
    curl -fsSL --retry 3 "https://codeload.github.com/$REPO/tar.gz/refs/heads/main" | tar -xz -C "$tmp"
    src="$(find "$tmp" -mindepth 1 -maxdepth 1 -type d | head -1)"
  fi
  note "Compiling (about 2–5 minutes the first time)…"
  (cd "$src" && cargo build --release --locked)
  cp "$src/target/release/$APP" "$dest"
  [ -n "$tmp" ] && rm -rf "$tmp"
  return 0
}

install_app() {
  local from_source="$1" dir tmpbin
  step "home-karaoke"
  dir="$(bin_dir)"
  mkdir -p "$dir"
  tmpbin="$(mktemp)"
  if [ "$from_source" = 1 ]; then
    build_from_source "$tmpbin"
  elif download_release "$tmpbin"; then
    ok "downloaded the prebuilt app"
  else
    warn "No prebuilt download available; building from source instead."
    build_from_source "$tmpbin"
  fi
  chmod 755 "$tmpbin"
  # Files fetched by a browser get quarantined; curl's don't, but be sure.
  xattr -d com.apple.quarantine "$tmpbin" 2>/dev/null || true
  mv -f "$tmpbin" "$dir/$APP"
  ok "installed $("$dir/$APP" --version) → $dir/$APP"

  # A short alias, unless something else is already called that.
  if [ ! -e "$dir/karaoke" ] || [ "$(readlink "$dir/karaoke" 2>/dev/null)" = "$APP" ]; then
    ln -sf "$APP" "$dir/karaoke"
    ok "alias: karaoke"
  fi
  case ":$PATH:" in
    *":$dir:"*) ;;
    *) warn "$dir is not on your PATH yet; open a new terminal window." ;;
  esac
}

uninstall() {
  step "Removing home-karaoke"
  load_brew_env || true
  local dir removed=0
  for dir in "${KARAOKE_BIN_DIR:-}" /opt/homebrew/bin /usr/local/bin "$HOME/.local/bin"; do
    [ -n "$dir" ] || continue
    if [ -e "$dir/$APP" ]; then
      rm -f "$dir/$APP" && ok "removed $dir/$APP" && removed=1
    fi
    if [ "$(readlink "$dir/karaoke" 2>/dev/null)" = "$APP" ]; then
      rm -f "$dir/karaoke" && ok "removed $dir/karaoke"
    fi
  done
  [ "$removed" = 1 ] || note "home-karaoke was not installed."
  note "Your settings and downloaded songs are kept in:"
  note "  ~/Library/Application Support/home-karaoke"
  note "  ~/Library/Caches/home-karaoke"
  note "Delete those folders too to remove everything."
}

next_steps() {
  step "Ready to sing"
  cat <<EOF

  ${BOLD}Before the first song${RESET}
  1. Plug in ${BOLD}wired headphones${RESET} for the singer and a ${BOLD}wired or USB mic${RESET}
     (not a Bluetooth headset mic: it adds a long delay).
  2. For listeners on Bluetooth headphones, make a ${BOLD}Multi-Output Device${RESET}:
     Audio MIDI Setup → ＋ → Create Multi-Output Device → tick each pair,
     and tick Drift Correction for all but the first.
  3. Start the app:   ${GREEN}${BOLD}karaoke${RESET}
     Your terminal asks for microphone access the first time; allow it.
  4. In the app press ${BOLD}4${RESET} (Setup): pick the mic, the singer headphones and
     the Multi-Output Device, then press ${BOLD}c${RESET} with a headphone cup held
     to the mic to measure the delay. Press ${BOLD}?${RESET} any time for keys.

  Update later by running the same install command again.
EOF
  if [ -r /dev/tty ] && [ "$ASSUME_YES" = 0 ] && confirm "Open Audio MIDI Setup now?"; then
    open -a "Audio MIDI Setup" || true
  fi
}

main() {
  local from_source=0 deps=1 mode=install
  for arg in "$@"; do
    case "$arg" in
      --uninstall) mode=uninstall ;;
      --from-source) from_source=1 ;;
      --yes|-y) ASSUME_YES=1 ;;
      --no-deps) deps=0 ;;
      -h|--help)
        printf '%s\n' "Usage: install.sh [--uninstall] [--from-source] [--yes] [--no-deps]" \
          "  --uninstall     remove the app (keeps Homebrew and the tools)" \
          "  --from-source   build from source instead of downloading" \
          "  --yes           don't ask; answer yes to everything" \
          "  --no-deps       skip installing yt-dlp, ffmpeg and mpv"
        return 0 ;;
      *) die "Unknown option: $arg (try --help)" ;;
    esac
  done

  printf '%s♪ home-karaoke installer%s\n' "$BOLD$MAGENTA" "$RESET"
  if [ "$mode" = uninstall ]; then
    uninstall
    return 0
  fi
  check_mac
  ensure_brew
  [ "$deps" = 1 ] && ensure_tools
  install_app "$from_source"
  next_steps
}

main "$@"
