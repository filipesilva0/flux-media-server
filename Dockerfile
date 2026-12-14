# syntax=docker/dockerfile:1

# ---- build the server ----
FROM rust:1-alpine AS build
WORKDIR /src
RUN apk add --no-cache musl-dev
COPY server/Cargo.toml server/Cargo.lock ./server/
# cache dependencies separately from the source
RUN mkdir -p server/src && echo 'fn main() {}' > server/src/main.rs \
 && cargo build --release --manifest-path server/Cargo.toml \
 && rm -rf server/src
COPY server/src ./server/src
RUN touch server/src/main.rs && cargo build --release --manifest-path server/Cargo.toml

# ---- runtime image ----
FROM alpine:3
# ffmpeg/ffprobe: reading files and converting what browsers can't play
RUN apk add --no-cache ffmpeg
COPY --from=build /src/server/target/release/flux-server /usr/local/bin/flux-server
COPY web /app/web

ENV FLUX_PORT=8484 \
    FLUX_WEB_DIR=/app/web
VOLUME ["/config"]
EXPOSE 8484 6881 6881/udp
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD wget -qO- http://127.0.0.1:8484/api/health >/dev/null || exit 1

LABEL org.opencontainers.image.title="Flux Media Server" \
      org.opencontainers.image.source="https://github.com/filipesilva0/flux-media-server" \
      org.opencontainers.image.licenses="AGPL-3.0-only"

ENTRYPOINT ["/usr/local/bin/flux-server"]
