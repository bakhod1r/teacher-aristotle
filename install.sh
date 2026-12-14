#!/bin/sh
# Installs the Teacher Aristotle web studio, and optionally the agent skill.
#
#   curl -fsSL https://raw.githubusercontent.com/bakhod1r/teacher-aristotle/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/bakhod1r/teacher-aristotle/main/install.sh | sh -s -- --skill
#
# It downloads the release binary for this machine and checks its SHA-256. When there is no
# binary for the platform it builds from source with cargo. Nothing is installed outside
# the chosen prefix (default ~/.local) and, with --skill, ~/.claude/skills/teacher-aristotle.
set -eu

REPO="bakhod1r/teacher-aristotle"
BIN_NAME="teacher-aristotle-web"
PREFIX="${TEACHER_ARISTOTLE_PREFIX:-$HOME/.local}"
VERSION="${TEACHER_ARISTOTLE_VERSION:-latest}"
# Where release files are fetched from. Only changed by tests.
BASE_URL="${TEACHER_ARISTOTLE_BASE_URL:-}"
FROM_SOURCE=0
WITH_SKILL=0
SKILL_ONLY=0

usage() {
  cat <<'EOF'
Usage: install.sh [options]

  --prefix DIR     Install the binary to DIR/bin (default: ~/.local)
  --version TAG    Install this release, for example v0.6.1 (default: latest)
  --from-source    Build with cargo instead of downloading a binary
  --skill          Also install the agent skill to ~/.claude/skills/teacher-aristotle
  --skill-only     Install only the agent skill
  -h, --help       Show this help

Environment: TEACHER_ARISTOTLE_PREFIX, TEACHER_ARISTOTLE_VERSION,
TEACHER_ARISTOTLE_KEEP_TMP=1 (keep the temporary directory).
EOF
}

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) [ $# -ge 2 ] || die "--prefix needs a directory"; PREFIX="$2"; shift 2 ;;
    --prefix=*) PREFIX="${1#--prefix=}"; shift ;;
    --version) [ $# -ge 2 ] || die "--version needs a tag"; VERSION="$2"; shift 2 ;;
    --version=*) VERSION="${1#--version=}"; shift ;;
    --from-source) FROM_SOURCE=1; shift ;;
    --skill) WITH_SKILL=1; shift ;;
    --skill-only) WITH_SKILL=1; SKILL_ONLY=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; die "unknown option: $1" ;;
  esac
done

[ -n "$PREFIX" ] || die "the prefix is empty"
case "$PREFIX" in /*) ;; *) die "the prefix must be an absolute path: $PREFIX" ;; esac
case "$VERSION" in
  latest) ;;
  v[0-9]*) case "$VERSION" in *[!A-Za-z0-9._-]*) die "invalid version: $VERSION" ;; esac ;;
  [0-9]*) VERSION="v$VERSION"; case "$VERSION" in *[!A-Za-z0-9._-]*) die "invalid version: $VERSION" ;; esac ;;
  *) die "invalid version: $VERSION (expected something like v0.6.1)" ;;
esac

have curl || die "curl is required"
have tar || die "tar is required"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/teacher-aristotle-install.XXXXXX")"
cleanup() {
  if [ "${TEACHER_ARISTOTLE_KEEP_TMP:-0}" = 1 ]; then
    say "Temporary files kept in $TMP"
  else
    rm -rf "$TMP"
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

fetch() { # fetch URL FILE
  curl -fsSL --proto '=https,file' --retry 2 -o "$2" "$1"
}

sha256_of() {
  if have sha256sum; then
    sha256sum "$1" | cut -d' ' -f1
  elif have shasum; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    die "sha256sum or shasum is required to check the download"
  fi
}

target_triple() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$arch" in
    arm64|aarch64) arch="aarch64" ;;
    x86_64|amd64) arch="x86_64" ;;
    *) return 1 ;;
  esac
  case "$os" in
    Darwin) say "$arch-apple-darwin" ;;
    Linux) say "$arch-unknown-linux-gnu" ;;
    *) return 1 ;;
  esac
}

release_url() { # release_url FILE
  if [ -n "$BASE_URL" ]; then
    say "$BASE_URL/$1"
  elif [ "$VERSION" = latest ]; then
    say "https://github.com/$REPO/releases/latest/download/$1"
  else
    say "https://github.com/$REPO/releases/download/$VERSION/$1"
  fi
}

# Puts the checked binary at $TMP/out/$BIN_NAME. Returns 1 when no binary could be downloaded.
download_binary() {
  target="$(target_triple)" || { say "No release binary for $(uname -s) $(uname -m)."; return 1; }
  asset="$BIN_NAME-$target.tar.gz"
  say "Downloading $asset ($VERSION)..."
  fetch "$(release_url "$asset")" "$TMP/$asset" || { say "Could not download $asset."; return 1; }
  fetch "$(release_url SHA256SUMS)" "$TMP/SHA256SUMS" || die "the release has no SHA256SUMS file; refusing an unchecked binary"
  want="$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1 }' "$TMP/SHA256SUMS" | head -n 1)"
  [ -n "$want" ] || die "SHA256SUMS has no entry for $asset"
  got="$(sha256_of "$TMP/$asset")"
  [ "$want" = "$got" ] || die "checksum mismatch for $asset (expected $want, got $got)"
  mkdir -p "$TMP/out"
  tar -xzf "$TMP/$asset" -C "$TMP/out" "$BIN_NAME" || die "the archive does not contain $BIN_NAME"
  [ -f "$TMP/out/$BIN_NAME" ] || die "the archive does not contain $BIN_NAME"
}

# Fetches the repository source into $TMP/src (once).
fetch_source() {
  [ -d "$TMP/src" ] && return 0
  if [ "$VERSION" = latest ]; then
    url="https://github.com/$REPO/archive/refs/heads/main.tar.gz"
  else
    url="https://github.com/$REPO/archive/refs/tags/$VERSION.tar.gz"
  fi
  say "Downloading the source..."
  fetch "$url" "$TMP/src.tar.gz" || die "could not download $url"
  mkdir -p "$TMP/src"
  tar -xzf "$TMP/src.tar.gz" -C "$TMP/src" --strip-components 1
}

build_from_source() {
  have cargo || die "cargo is required to build from source. Install Rust from https://rustup.rs and run this again."
  fetch_source
  say "Building from source (this takes a few minutes)..."
  (cd "$TMP/src/webapp-rs" && cargo build --release --locked)
  mkdir -p "$TMP/out"
  cp "$TMP/src/webapp-rs/target/release/$BIN_NAME" "$TMP/out/$BIN_NAME"
}

install_binary() {
  dest_dir="$PREFIX/bin"
  dest="$dest_dir/$BIN_NAME"
  mkdir -p "$dest_dir"
  chmod 755 "$TMP/out/$BIN_NAME"
  # Replace by rename: overwriting a running binary in place can get it killed on Apple silicon.
  cp "$TMP/out/$BIN_NAME" "$dest.new"
  mv -f "$dest.new" "$dest"
  installed="$("$dest" --version 2>/dev/null || true)"
  [ -n "$installed" ] || die "$dest was installed but does not run on this machine"
  say "Installed $installed to $dest"
}

install_skill() {
  fetch_source
  [ -f "$TMP/src/teacher-aristotle/SKILL.md" ] || die "the source has no teacher-aristotle/SKILL.md"
  skills="$HOME/.claude/skills"
  mkdir -p "$skills/teacher-aristotle"
  cp -R "$TMP/src/teacher-aristotle/." "$skills/teacher-aristotle/"
  say "Installed the agent skill to $skills/teacher-aristotle"
  have python3 || say "Note: the skill needs python3 for its state script; it was not found on PATH."
}

if [ "$SKILL_ONLY" = 0 ]; then
  if [ "$FROM_SOURCE" = 1 ]; then
    build_from_source
  elif ! download_binary; then
    say "Falling back to a build from source."
    build_from_source
  fi
  install_binary
fi

[ "$WITH_SKILL" = 1 ] && install_skill

if [ "$SKILL_ONLY" = 0 ]; then
  say ""
  case ":$PATH:" in
    *":$PREFIX/bin:"*) say "Start it with:  $BIN_NAME --open" ;;
    *)
      say "Start it with:  $PREFIX/bin/$BIN_NAME --open"
      say "To run it by name, add $PREFIX/bin to your PATH."
      ;;
  esac
  say "It opens http://teacher-aristotle.localhost:3847 in your browser."
  say "Add --short-url and the address needs no port: http://teacher-aristotle.localhost"
  say "After the first visit, typing 'teacher-aristotle' in the address bar brings it back."
  say "An already running copy keeps the old version until you restart it."
fi
