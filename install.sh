#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/thanhdat13712-web/droidcast.git"
INSTALL_DIR="$HOME/.local/share/droidcast"
BIN_DIR="$HOME/.local/bin"
WRAPPER_PATH="$BIN_DIR/droidcast"

echo "==> Checking system dependencies..."
if command -v dnf >/dev/null 2>&1; then
    echo "==> Detected Fedora/DNF. Installing required packages..."
    sudo dnf install -y \
        git \
        curl \
        android-tools \
        clang \
        pkgconf-pkg-config \
        SDL2-devel

    if ! rpm -q ffmpeg-free-devel >/dev/null 2>&1 && ! rpm -q ffmpeg-devel >/dev/null 2>&1; then
        echo "==> Installing FFmpeg development headers..."
        sudo dnf install -y ffmpeg-free-devel || sudo dnf install -y ffmpeg-devel
    fi
elif command -v apt-get >/dev/null 2>&1; then
    echo "==> Detected Debian/Ubuntu (apt-get). Installing required packages..."
    sudo apt-get update
    sudo apt-get install -y \
        git \
        curl \
        adb \
        build-essential \
        clang \
        pkg-config \
        libsdl2-dev \
        libavcodec-dev \
        libavformat-dev \
        libavutil-dev \
        libswscale-dev
else
    cat >&2 <<'EOF'
Error: Unsupported package manager (expected 'dnf' or 'apt-get').
Please install the following dependencies manually, then re-run or build from source:
  - git, curl
  - adb (android-tools)
  - C/C++ compiler toolchain (gcc/build-essential), clang, pkg-config
  - SDL2 development headers (SDL2-devel / libsdl2-dev)
  - FFmpeg development headers (libavcodec, libavformat, libavutil, libswscale)
  - Rust toolchain >= 1.85 (rustup / cargo)
EOF
    exit 1
fi

if [ -d "$HOME/.cargo/bin" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "==> Rust (cargo) not found. Installing via rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    if [ -f "$HOME/.cargo/env" ]; then
        # shellcheck disable=SC1091
        source "$HOME/.cargo/env"
    fi
fi

if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1091
    source "$HOME/.cargo/env"
fi

echo "==> Fetching droidcast source into $INSTALL_DIR..."
mkdir -p "$(dirname "$INSTALL_DIR")"
if [ -d "$INSTALL_DIR/.git" ]; then
    if ! git -C "$INSTALL_DIR" diff --quiet HEAD -- profiles/; then
        echo "==> Local changes detected in profiles/; backing up custom HUD profiles..."
        PROFILE_BACKUP_DIR="$(mktemp -d)"
        for profile_file in "$INSTALL_DIR"/profiles/*.toml; do
            [ -e "$profile_file" ] || continue
            cp -p "$profile_file" "$PROFILE_BACKUP_DIR/"
        done
        if [ -f "$INSTALL_DIR/profiles/free_fire.toml" ]; then
            cp -p "$INSTALL_DIR/profiles/free_fire.toml" "$INSTALL_DIR/profiles/free_fire.toml.bak"
        fi

        git -C "$INSTALL_DIR" checkout -- profiles/
        if ! git -C "$INSTALL_DIR" pull --ff-only; then
            for profile_file in "$PROFILE_BACKUP_DIR"/*.toml; do
                [ -e "$profile_file" ] || continue
                cp -p "$profile_file" "$INSTALL_DIR/profiles/"
            done
            rm -rf "$PROFILE_BACKUP_DIR"
            echo "Error: git pull --ff-only failed; restored custom profiles in $INSTALL_DIR/profiles/." >&2
            exit 1
        fi

        for profile_file in "$PROFILE_BACKUP_DIR"/*.toml; do
            [ -e "$profile_file" ] || continue
            cp -p "$profile_file" "$INSTALL_DIR/profiles/"
        done
        rm -rf "$PROFILE_BACKUP_DIR"
        echo "==> Preserved custom HUD settings in $INSTALL_DIR/profiles/free_fire.toml (backup saved at $INSTALL_DIR/profiles/free_fire.toml.bak)."
    else
        git -C "$INSTALL_DIR" pull --ff-only
    fi
elif [ -e "$INSTALL_DIR" ]; then
    echo "Error: $INSTALL_DIR already exists and is not a git repository." >&2
    exit 1
else
    git clone "$REPO_URL" "$INSTALL_DIR"
fi

echo "==> Building release binary (cargo build --release)..."
(cd "$INSTALL_DIR" && cargo build --release)

echo "==> Creating launcher wrapper at $WRAPPER_PATH..."
mkdir -p "$BIN_DIR"
cat <<'EOF' > "$WRAPPER_PATH"
#!/usr/bin/env bash
cd "$HOME/.local/share/droidcast" || exit 1
exec ./target/release/droidcast-rs "$@"
EOF
chmod +x "$WRAPPER_PATH"

echo ""
echo "Installation complete!"
echo "  Source & assets : $INSTALL_DIR"
echo "  Keymap profile  : $INSTALL_DIR/profiles/free_fire.toml"
echo "  Launcher        : $WRAPPER_PATH"

case ":$PATH:" in
    *":$BIN_DIR:"*)
        echo ""
        echo "Run 'droidcast' (or 'droidcast --help') after connecting your Android device via USB."
        ;;
    *)
        echo ""
        echo "Note: $BIN_DIR is not in your PATH."
        echo "Add this line to ~/.bashrc or ~/.zshrc, then restart your shell:"
        echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
        echo "Or run directly with: $WRAPPER_PATH"
        ;;
esac
