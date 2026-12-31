FROM ubuntu:24.04 AS builder

ARG NODE_VERSION=24.18.0
ARG NODE_SHA256_AMD64=55aa7153f9d88f28d765fcdad5ae6945b5c0f98a36881703817e4c450fa76742
ARG NODE_SHA256_ARM64=58c9520501f6ae2b52d5b210444e24b9d0c029a58c5011b797bc1fe7105886f6
ARG PNPM_VERSION=10.8.1

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    binutils \
    ca-certificates \
    curl \
    git \
    jq \
    just \
    libayatana-appindicator3-dev \
    libdbus-1-dev \
    libgtk-3-dev \
    librsvg2-dev \
    libwebkit2gtk-4.1-dev \
    makeself \
    patchelf \
    pkg-config \
    python3 \
    python3-dev \
    python3-pip \
    python3-venv \
    ripgrep \
    util-linux \
    xz-utils \
    zstd \
    && rm -rf /var/lib/apt/lists/*

# Install the pinned Node.js release matching root package.json engines.node
# instead of Ubuntu 24.04's legacy nodejs 18.x package.
RUN architecture="$(dpkg --print-architecture)" \
    && case "${architecture}" in \
         amd64) node_arch="x64"; node_sha256="${NODE_SHA256_AMD64}" ;; \
         arm64) node_arch="arm64"; node_sha256="${NODE_SHA256_ARM64}" ;; \
         *) echo "Unsupported Node.js architecture: ${architecture}" >&2; exit 1 ;; \
       esac \
    && node_archive="node-v${NODE_VERSION}-linux-${node_arch}.tar.xz" \
    && curl -fsSLo "/tmp/${node_archive}" "https://nodejs.org/dist/v${NODE_VERSION}/${node_archive}" \
    && echo "${node_sha256}  /tmp/${node_archive}" | sha256sum -c - \
    && tar -xJf "/tmp/${node_archive}" -C /usr/local --strip-components=1 \
    && rm -f "/tmp/${node_archive}" \
    && test "$(node --version)" = "v${NODE_VERSION}" \
    && npm install -g "pnpm@${PNPM_VERSION}" \
    && test "$(pnpm --version)" = "${PNPM_VERSION}"

# Pre-install clippy and rustfmt to match rust-toolchain.toml so ephemeral
# container runs never re-download components on startup.
RUN curl https://sh.rustup.rs -sSf | bash -s -- -y \
    --profile minimal \
    --default-toolchain stable \
    --component clippy \
    --component rustfmt

ENV PATH="/root/.cargo/bin:${PATH}"

WORKDIR /workspace/fullmag

# Optional headless GUI runtime & screenshot diagnostic stage (Xvfb + Fluxbox + WebKitGTK).
FROM builder AS gui-diag

RUN apt-get update && apt-get install -y --no-install-recommends \
    adwaita-icon-theme \
    dbus-x11 \
    fluxbox \
    fonts-dejavu-core \
    imagemagick \
    libgl1-mesa-dri \
    libglx-mesa0 \
    procps \
    python3-psutil \
    python3-xlib \
    x11-utils \
    xauth \
    xvfb \
    && rm -rf /var/lib/apt/lists/*

# Keep the default target (when `docker build` / `podman build` is invoked
# without `--target`) identical to the lean `builder` stage so existing Docker
# scripts do not pull headless GUI diagnostic packages by default.
FROM builder AS default
