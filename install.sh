#!/bin/sh
set -eu

REPO="mhosseinab/termos"
INSTALL_DIR="${TERMOS_INSTALL_DIR:-$HOME/.local/bin}"

fetch() {
  if command -v curl >/dev/null 2>&1; then
    if [ "$#" -eq 2 ]; then
      curl --proto '=https' --tlsv1.2 -fL "$1" -o "$2"
    else
      curl --proto '=https' --tlsv1.2 -fsSL "$1"
    fi
  elif command -v wget >/dev/null 2>&1; then
    if [ "$#" -eq 2 ]; then
      wget -qO "$2" "$1"
    else
      wget -qO- "$1"
    fi
  else
    echo "Error: curl or wget is required to install termos." >&2
    exit 1
  fi
}

os=$(uname -s)
arch=$(uname -m)

case "$os" in
  Linux)
    case "$arch" in
      x86_64|amd64) asset="linux-x86_64" ;;
      aarch64|arm64) asset="linux-aarch64" ;;
      *)
        echo "No prebuilt Linux binary for $arch yet. Install with: cargo install --git https://github.com/$REPO" >&2
        exit 1
        ;;
    esac
    ;;
  Darwin)
    case "$arch" in
      arm64|aarch64) asset="macos-aarch64" ;;
      x86_64) asset="macos-x86_64" ;;
      *)
        echo "Unsupported macOS architecture: $arch" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $os" >&2
    exit 1
    ;;
esac

echo "Fetching latest TermOS release from $REPO..."
if ! meta=$(fetch "https://api.github.com/repos/$REPO/releases/latest"); then
  echo "Error: could not fetch the latest published release from $REPO." >&2
  echo "Check https://github.com/$REPO/releases for a release with assets, or build from source:" >&2
  echo "  cargo install --locked --git https://github.com/$REPO --branch main" >&2
  exit 1
fi
tag=$(printf '%s' "$meta" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1)
if [ -z "$tag" ]; then
  echo "Error: could not determine latest release tag from GitHub." >&2
  exit 1
fi

url="https://github.com/$REPO/releases/download/${tag}/termos-${tag}-${asset}.tar.gz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading TermOS ${tag} (${asset})..."
fetch "$url" "$tmp/termos.tar.gz"

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f1
  else
    return 1
  fi
}

if [ "${TERMOS_SKIP_VERIFY:-0}" = "1" ]; then
  echo "Warning: skipping checksum verification (TERMOS_SKIP_VERIFY=1)." >&2
else
  echo "Verifying checksum..."
  fetch "${url}.sha256" "$tmp/termos.tar.gz.sha256"
  expected=$(cut -d ' ' -f1 < "$tmp/termos.tar.gz.sha256" | head -n1)
  if ! actual=$(sha256_of "$tmp/termos.tar.gz"); then
    echo "Error: sha256sum or shasum is required to verify the download (set TERMOS_SKIP_VERIFY=1 to bypass)." >&2
    exit 1
  fi
  if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
    echo "Error: checksum mismatch for termos-${tag}-${asset}.tar.gz; refusing to install." >&2
    echo "  expected: ${expected:-<missing>}" >&2
    echo "  actual:   $actual" >&2
    exit 1
  fi
fi

mkdir -p "$INSTALL_DIR"
tar -xzf "$tmp/termos.tar.gz" -C "$tmp"
mv "$tmp/termos" "$INSTALL_DIR/termos"
chmod +x "$INSTALL_DIR/termos"

if [ "$os" = "Darwin" ] && command -v xattr >/dev/null 2>&1; then
  xattr -d com.apple.quarantine "$INSTALL_DIR/termos" 2>/dev/null || true
fi

echo "Installed $("$INSTALL_DIR/termos" --version) to $INSTALL_DIR/termos"

add_to_path_file() {
  rc_file="$1"
  line="$2"
  mkdir -p "$(dirname "$rc_file")"
  if [ -f "$rc_file" ] && grep -Fq "$INSTALL_DIR" "$rc_file" 2>/dev/null; then
    return 0
  fi
  if [ -f "$rc_file" ] && [ "$INSTALL_DIR" = "$HOME/.local/bin" ] && grep -Fq '.local/bin' "$rc_file" 2>/dev/null; then
    return 0
  fi
  printf '\n# Added by TermOS installer\n%s\n' "$line" >> "$rc_file"
  updated_rcs="${updated_rcs:+$updated_rcs, }$rc_file"
}

linked_path=""
updated_rcs=""
case ":${PATH:-}:" in
  *":$INSTALL_DIR:"*)
    echo "Run 'termos' from anywhere to launch TermOS."
    ;;
  *)
    for candidate in /opt/homebrew/bin /usr/local/bin; do
      case ":${PATH:-}:" in
        *":$candidate:"*)
          if [ -d "$candidate" ] && [ -w "$candidate" ]; then
            if ln -sf "$INSTALL_DIR/termos" "$candidate/termos" 2>/dev/null; then
              linked_path="$candidate/termos"
              break
            fi
          fi
          ;;
      esac
    done

    if [ "${TERMOS_NO_MODIFY_PATH:-0}" != "1" ]; then
      if [ "$INSTALL_DIR" = "$HOME/.local/bin" ]; then
        path_line='export PATH="$HOME/.local/bin:$PATH"'
        fish_line='fish_add_path "$HOME/.local/bin"'
      else
        path_line="export PATH=\"$INSTALL_DIR:\$PATH\""
        fish_line="fish_add_path \"$INSTALL_DIR\""
      fi

      shell_name=$(basename "${SHELL:-sh}")
      added_any=0
      if [ "$shell_name" = "zsh" ] || [ -f "$HOME/.zshrc" ] || [ "$os" = "Darwin" ]; then
        add_to_path_file "$HOME/.zshrc" "$path_line"
        added_any=1
      fi
      if [ "$shell_name" = "bash" ] || [ -f "$HOME/.bashrc" ]; then
        add_to_path_file "$HOME/.bashrc" "$path_line"
        added_any=1
      fi
      if [ "$shell_name" = "fish" ] || [ -f "$HOME/.config/fish/config.fish" ]; then
        add_to_path_file "$HOME/.config/fish/config.fish" "$fish_line"
        added_any=1
      fi
      if [ "$added_any" -eq 0 ]; then
        add_to_path_file "$HOME/.profile" "$path_line"
      fi
    fi

    if [ -n "$linked_path" ]; then
      echo "Linked $linked_path -> $INSTALL_DIR/termos"
      echo "Run 'termos' from anywhere right now to launch TermOS."
    elif [ -n "$updated_rcs" ]; then
      echo "Added $INSTALL_DIR to PATH in: $updated_rcs"
      echo "Open a new terminal (or run: export PATH=\"$INSTALL_DIR:\$PATH\") and type 'termos' from anywhere."
    else
      echo "Run 'termos' from anywhere after adding $INSTALL_DIR to your PATH:"
      echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
    fi
    ;;
esac
