#!/usr/bin/env bash
# Try to fetch a prebuilt `flightzen` binary for this runner from GitHub
# releases into $ROOT/bin. Exits non-zero on any failure; the caller falls
# back to building from source. Inputs: ROOT, FZ_VERSION (tag or "latest").
set -e

case "${RUNNER_OS:-$(uname -s)}-${RUNNER_ARCH:-$(uname -m)}" in
  Linux-X64|Linux-x86_64)     target=x86_64-unknown-linux-musl; ext=tar.gz ;;
  Linux-ARM64|Linux-aarch64)  target=aarch64-unknown-linux-musl;  ext=tar.gz ;;
  macOS-ARM64|Darwin-arm64)   target=aarch64-apple-darwin;      ext=tar.gz ;;
  macOS-X64|Darwin-x86_64)    target=x86_64-apple-darwin;       ext=tar.gz ;;
  Windows-X64|MINGW*-x86_64|CYGWIN*-x86_64)
                              target=x86_64-pc-windows-msvc;    ext=zip ;;
  *) exit 1 ;;
esac

asset="flightzen-$target.$ext"
repo="kaalZ-aerospace/flightzen"
if [ -z "$FZ_VERSION" ] || [ "$FZ_VERSION" = "latest" ]; then
  url="https://github.com/$repo/releases/latest/download/$asset"
else
  v="${FZ_VERSION#v}"
  url="https://github.com/$repo/releases/download/v$v/$asset"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$url" -o "$tmp/$asset"
if curl -fsSL "$url.sha256" -o "$tmp/$asset.sha256" 2>/dev/null; then
  if command -v sha256sum >/dev/null; then
    (cd "$tmp" && sha256sum -c "$asset.sha256")
  elif command -v shasum >/dev/null; then
    (cd "$tmp" && shasum -a 256 -c "$asset.sha256")
  else
    # No checksum tool: verify manually via openssl.
    want="$(cut -d' ' -f1 < "$tmp/$asset.sha256")"
    got="$(openssl dgst -sha256 -r "$tmp/$asset" | cut -d' ' -f1)"
    [ "$want" = "$got" ] || { echo "checksum mismatch for $asset" >&2; exit 1; }
  fi
fi

case "$ext" in
  tar.gz) tar -xzf "$tmp/$asset" -C "$tmp" ;;
  zip) (cd "$tmp" && tar -xf "$asset") ;;
esac

mkdir -p "$ROOT/bin"
bin="flightzen"
[ "$ext" = "zip" ] && bin="flightzen.exe"
cp "$tmp/$bin" "$ROOT/bin/$bin"
chmod 755 "$ROOT/bin/$bin"
echo "using prebuilt $asset" >&2
