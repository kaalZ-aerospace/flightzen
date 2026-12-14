# flightzen — static musl binary on an empty base. No libc, no shell, no
# package manager: the image is the binary and nothing else.
#
# Build context layout (prepared by docker-publish.yml, or by hand):
#   amd64/flightzen   x86_64-unknown-linux-musl release binary
#   arm64/flightzen   aarch64-unknown-linux-musl release binary
#
#   docker buildx build --platform linux/amd64 -t flightzen .
#   echo '...' | docker run --rm -i flightzen explain -
#
# No buildx? Copy your platform's binary next to this Dockerfile and replace
# the COPY line with `COPY flightzen /flightzen`, then `docker build`.

FROM scratch
ARG TARGETARCH
COPY ${TARGETARCH}/flightzen /flightzen
ENTRYPOINT ["/flightzen"]
CMD ["--help"]
