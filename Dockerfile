FROM docker.io/library/node:24-trixie-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/index.html web/vite.config.ts ./
COPY web/src/ src/
COPY web/public/ public/
RUN npm run build

FROM docker.io/library/rust:1.100-trixie AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends gcc-mingw-w64-i686 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src/ src/
COPY engine/ engine/
COPY --from=web /web/dist /web-dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    UU_WEB_DIST=/web-dist cargo build --locked --release && install -m 0755 target/release/uu-linux-hybrid /usr/local/bin/uu-linux-hybrid

FROM docker.io/library/debian:trixie-slim
RUN dpkg --add-architecture i386 \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
       7zip ca-certificates curl dnsutils fonts-wine iproute2 libpcap0.8t64:i386 \
       nftables openssl slirp4netns util-linux wine wine32:i386 \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /var/lib/uulinux/components /var/lib/uulinux/state /run/uulinux /var/cache/uulinux \
    && chown -R 1000:1000 /var/lib/uulinux /run/uulinux /var/cache/uulinux
COPY --from=build /usr/local/bin/uu-linux-hybrid /usr/local/bin/uu-linux-hybrid
ENV HOME=/run/uulinux \
    XDG_CONFIG_HOME=/etc \
    UU_LISTEN=127.0.0.1:8787 \
    UU_SMS_TEST=1 \
    UU_COMPONENTS_DIR=/var/lib/uulinux/components \
    UU_CREDENTIAL_BACKEND=file \
    UU_CREDENTIAL_PATH=/var/lib/uulinux/state/account.file.cred \
    UU_CREDENTIAL_KEY_PATH=/run/secrets/uulinux-key \
    UU_CACHE_DIR=/var/cache/uulinux \
    UU_WINE_RUNTIME_DIR=/run/uulinux/wine \
    UU_INSTALL_TEMP_DIR=/run/uulinux/install
WORKDIR /
USER 1000:1000
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/uu-linux-hybrid"]
