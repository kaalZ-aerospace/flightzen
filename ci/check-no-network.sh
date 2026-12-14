#!/bin/sh
# Verifies that flightzen cannot make network calls: the shipped crates'
# source never touches sockets or an HTTP/TLS stack, and the binary's
# dependency tree contains no networking crates. Run in CI (zero-deps job)
# and by hand before release.
set -eu
cd "$(dirname "$0")/.."

# 1. No socket / HTTP / TLS / DNS API use in the crates that ship.
if grep -rnE 'std::net|TcpStream|UdpSocket|reqwest|hyper::|ureq|curl|native_tls|native-tls|rustls|openssl|dns_lookup|getaddrinfo' \
    crates/flightzen/src crates/flightzen-core/src wasm/src 2>/dev/null; then
    echo "FAIL: networking API found in shipped source" >&2
    exit 1
fi

# 2. No networking crates in the binary's normal dependency tree.
deps=$(cargo tree -p flightzen -e normal --prefix none 2>/dev/null | sed 's/ .*//' | sort -u)
for bad in reqwest hyper ureq curl tokio async-std smol native-tls rustls openssl openssl-sys isahc surf attohttpc httpure tiny_http minreq actix-rt trust-dns-resolver hickory-resolver socket2 mio; do
    if echo "$deps" | grep -qx "$bad"; then
        echo "FAIL: networking crate \`$bad\` in flightzen's dependency tree" >&2
        exit 1
    fi
done

# 3. flightzen-core stays zero-dependency (belt and braces; the zero-deps
#    job checks this too).
if [ "$(cargo tree -p flightzen-core -e normal --prefix none 2>/dev/null | grep -vc '^flightzen-core')" -ne 0 ]; then
    echo "FAIL: flightzen-core gained a runtime dependency" >&2
    exit 1
fi

echo "ok: flightzen makes no network calls (no socket/TLS code, no net crates)"
