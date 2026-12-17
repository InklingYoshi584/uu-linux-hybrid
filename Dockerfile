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
COPY Cargo.toml Cargo.lock Makefile ./
COPY packaging/ packaging/
COPY crates/ crates/
COPY engine/ engine/
COPY --from=web /web/dist /web-dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    UU_WEB_DIST=/web-dist make build \
    && make DESTDIR=/stage install

FROM docker.io/library/debian:trixie-slim
RUN dpkg --add-architecture i386 \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
       7zip ca-certificates curl dnsutils fonts-wine iproute2 libpcap0.8t64:i386 \
       nftables openssl slirp4netns util-linux wine wine32:i386 \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 1000 -g 1000 -m 0700 /var/lib/uu-linux-hybrid
COPY --from=build /stage/usr/local/bin/uu-linux-hybrid-controld /usr/local/bin/
COPY --from=build /stage/usr/local/libexec/uu-linux-hybrid-hostd /usr/local/share/uu-linux-hybrid/host/
COPY --from=build /stage/usr/local/lib/systemd/system/ /usr/local/share/uu-linux-hybrid/host/
COPY --from=build /stage/usr/local/lib/sysusers.d/ /usr/local/share/uu-linux-hybrid/host/sysusers.d/
COPY packaging/helper packaging/uu-linux-hybrid-hostd-relay.* /usr/local/share/uu-linux-hybrid/host/
COPY compose.yaml compose.full.yaml compose.docker.yaml /opt/uu-linux-hybrid/
ENV HOME=/var/lib/uu-linux-hybrid \
    XDG_CONFIG_HOME=/etc \
    UU_LISTEN=127.0.0.1:8787 \
    UU_HOST_INGRESS=1 \
    UU_SMS_LOGIN_DEFAULT=1 \
    UU_COMPONENTS_DIR=/var/lib/uu-linux-hybrid/components \
    UU_CREDENTIAL_BACKEND=file \
    UU_CREDENTIAL_PATH=/var/lib/uu-linux-hybrid/state/account.file.cred \
    UU_CREDENTIAL_KEY_PATH=/var/lib/uu-linux-hybrid/account.key \
    UU_CACHE_DIR=/tmp/uu-linux-hybrid-cache \
    UU_WINE_RUNTIME_DIR=/tmp/uu-linux-hybrid-runtime/wine \
    UU_INSTALL_TEMP_DIR=/tmp/uu-linux-hybrid-runtime/install
RUN printf '%s\n' '#!/bin/sh' 'exec curl --noproxy "*" -fsS -o /dev/null -H "x-uu-linux-hybrid: 1" "http://$UU_LISTEN/api/components"' > /usr/local/bin/uu-linux-hybrid-health \
    && chmod 0755 /usr/local/bin/uu-linux-hybrid-health
WORKDIR /
USER 1000:1000
STOPSIGNAL SIGTERM
COPY --chmod=0755 packaging/container-entrypoint /usr/local/bin/uu-linux-hybrid-entrypoint
ENTRYPOINT ["/usr/local/bin/uu-linux-hybrid-entrypoint"]
