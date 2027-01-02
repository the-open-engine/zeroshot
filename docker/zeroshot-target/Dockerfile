# syntax=docker/dockerfile:1

ARG GH_VERSION=2.101.0

FROM node:24-trixie-slim AS release-assets
ARG GH_VERSION
ARG TARGETARCH
COPY scripts/distribution/build-restic.sh scripts/distribution/github-release-asset.js /usr/local/bin/
RUN --mount=type=secret,id=github_token \
    export GH_TOKEN="$(cat /run/secrets/github_token 2>/dev/null || true)" \
    && mkdir -p /out/github-cli \
    && build-restic.sh /out --source-only \
    && node /usr/local/bin/github-release-asset.js cli/cli "v${GH_VERSION}" \
        "gh_${GH_VERSION}_checksums.txt" /out/github-cli/checksums.txt \
    && echo "f8bbc37fc5568a6a162d1a67b1e9c1afa9139f7b5a46dcde4a57bdaa0db33b60  /out/github-cli/checksums.txt" | sha256sum --check - \
    && node /usr/local/bin/github-release-asset.js cli/cli "v${GH_VERSION}" \
        "gh_${GH_VERSION}_linux_${TARGETARCH}.deb" "/out/github-cli/gh_${GH_VERSION}_linux_${TARGETARCH}.deb" \
    && cd /out/github-cli && sha256sum --check --ignore-missing checksums.txt
# Antigravity publishes one executable per platform; its release manifest names the digest.
ARG ANTIGRAVITY_RELEASE=1.6.1-5833254750781440
RUN case "$TARGETARCH" in \
      amd64) asset=linux-x64/cli_linux_x64.tar.gz \
        sha512=30b9f46b8d3574f6b264ea4599d98ef026e32b46e0bcb1605221d8e2796968adf7ab5e5fafefde73719bca5fc3cc481fdc2716061d0463c76961533e3ebcf2c0 ;; \
      arm64) asset=linux-arm/cli_linux_arm64.tar.gz \
        sha512=285b61051acd1d6ff45caf837e7ec8c967fd19ebaae3f9f497f1e1518d90c7eed0cff59a5d210d59f52488655868e405f4fef4cd3d9c9908cd7288edf75cd474 ;; \
      *) echo "unsupported Antigravity architecture: $TARGETARCH" >&2; exit 2 ;; \
    esac \
    && node -e 'fetch(process.argv[1]).then(async (response) => { \
        if (!response.ok) throw new Error(`HTTP ${response.status}`); \
        require("node:fs").writeFileSync(process.argv[2], Buffer.from(await response.arrayBuffer())); })' \
        "https://storage.googleapis.com/antigravity-public/antigravity-cli/${ANTIGRAVITY_RELEASE}/${asset}" \
        /tmp/antigravity.tar.gz \
    && echo "${sha512}  /tmp/antigravity.tar.gz" | sha512sum --check - \
    && tar -xzf /tmp/antigravity.tar.gz -C /out antigravity

FROM node:24-trixie-slim AS ui-builder

WORKDIR /src
COPY ui/package.json ui/package-lock.json ./ui/
RUN npm --prefix ui ci --ignore-scripts
COPY ui ./ui
RUN npm --prefix ui run build

FROM rust:1.97.0-trixie AS rust-toolchain
RUN rustup component add rustfmt clippy \
    && mkdir -p /opt/rustup \
    && cp -a /usr/local/rustup/. /opt/rustup/ \
    && cp -a /usr/local/cargo/bin /opt/rustup/bin \
    && chmod -R go-w /opt/rustup

FROM golang:1.27.1-trixie@sha256:9baa6b4187bbb98d240372a8a235ac0bb6b5ddd52bba1431dc2f7c0705862728 AS restic-builder
ARG TARGETARCH
ENV CGO_ENABLED=0 GOTOOLCHAIN=local GOFLAGS=-p=4 \
    ZEROSHOT_RESTIC_SOURCE_ARCHIVE=/tmp/restic.tar.gz
COPY scripts/distribution/build-restic.sh /usr/local/bin/build-restic
COPY --from=release-assets /out/restic.tar.gz /tmp/restic.tar.gz
RUN case "$TARGETARCH" in \
      amd64) target=x86_64-unknown-linux-musl ;; \
      arm64) target=aarch64-unknown-linux-musl ;; \
      *) echo "unsupported Restic architecture: $TARGETARCH" >&2; exit 2 ;; \
    esac \
    && build-restic /out "$target" \
    && cp "/out/$target/restic" /out/restic \
    && /out/restic version

FROM rust-toolchain AS builder

WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY zeroshot ./zeroshot
# Cargo resolves optional path dependencies even for the headless target.
COPY world/Cargo.toml world/Cargo.lock ./world/
COPY world/cli ./world/cli
COPY world/core ./world/core
COPY world/contract ./world/contract
COPY docs/assets/code-review/runtime.json ./docs/assets/code-review/runtime.json
COPY docs/assets/pr-review/runtime.json ./docs/assets/pr-review/runtime.json
COPY --from=ui-builder /src/ui/dist ./ui/dist

RUN cargo build --locked --release --package zeroshot --bin zeroshot --no-default-features --features ui,kubernetes

# Keep focused ownership and delivery regressions on the canonical image build's dependency path.
RUN apt-get update \
    && apt-get install --yes --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
COPY docs ./docs
COPY protocol ./protocol
COPY ui/src/fixtures ./ui/src/fixtures
COPY tests/fixtures ./tests/fixtures
RUN export CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
    && cargo test --locked --package zeroshot --lib --no-default-features --features ui \
        native_v2_local::contract_tests::worktrees -- --test-threads=2 \
    && cargo test --locked --package zeroshot --lib --no-default-features --features ui \
        native_v2_local::workspace::tests -- --test-threads=2 \
    && cargo test --locked --package zeroshot --lib --no-default-features --features ui \
        native_v2_local::contract_tests::local_git_metadata_rejects_invalid_records_and_bounds_untrusted_output -- --exact \
    && cargo test --locked --package zeroshot --lib --no-default-features --features ui \
        -- delivery_metadata native_v2_delivery::adapter::input::tests \
        native_v2_runner::response::tests::review_responses \
        native_v2_runner::tests::profile_identity \
        native_v2_delivery::tests::metadata_diagnostics native_v2_delivery::tests::conversations \
        source_code_provider::adapters::core::github::feedback::tests \
        --test-threads=2 \
    && cargo test --locked --package zeroshot --lib --no-default-features --features ui \
        -- native_v2_delivery::adapter::head native_v2_delivery::tests::head_update \
        native_v2_delivery::adapter::review::tests::queued_handoff \
        native_v2_delivery::tests::diagnostics::repair_push_updates_diagnostics_without_advancing_withdrawal_authority \
        source_code_provider::adapters::core::github::head::tests \
        source_code_provider::adapters::core::github::unit::queue_tests \
        --test-threads=2

FROM python:3.12.14-slim-trixie@sha256:78387bc3881b8273120a12ebe6c1ab22b018ccc2c9adf565ae1ac9b536e184ea AS python-runtime

FROM node:24-trixie-slim AS tooling

ARG COPILOT_VERSION=1.0.129
ARG CODEX_VERSION=0.179.0
ARG CLAUDE_CODE_VERSION=2.1.353
ARG PI_VERSION=1.10.0
ARG TARGETARCH
ARG GH_VERSION
ARG NPM_VERSION=11.19.1
ARG ZEROSHOT_VERSION=development
ARG VCS_REF=unknown

LABEL org.opencontainers.image.source="https://github.com/the-open-engine/zeroshot" \
      org.opencontainers.image.title="Zeroshot target" \
      org.opencontainers.image.version="${ZEROSHOT_VERSION}" \
      org.opencontainers.image.revision="${VCS_REF}"

# The asset stage verifies the pinned upstream manifest and package before installation.
COPY --from=release-assets /out/github-cli /tmp/github-cli

RUN cd /tmp/github-cli \
    && sha256sum --check --ignore-missing checksums.txt \
    && apt-get update \
    && apt-get upgrade --yes \
    && apt-get install --yes --no-install-recommends \
        bash \
        build-essential \
        ca-certificates \
        curl \
        docker-cli \
        docker-buildx \
        docker-compose \
        /tmp/github-cli/gh_${GH_VERSION}_linux_${TARGETARCH}.deb \
        git \
        openssh-client \
        libbz2-1.0 \
        libffi-dev \
        libgdbm6t64 \
        liblzma5 \
        libncursesw6 \
        libnss-wrapper \
        libreadline8t64 \
        libsqlite3-0 \
        libssl-dev \
        libuuid1 \
        pkgconf \
        procps \
        ripgrep \
    && install -d /usr/local/lib/zeroshot \
    && ln -s "/usr/lib/$(dpkg-architecture -qDEB_HOST_MULTIARCH)/libnss_wrapper.so" \
        /usr/local/lib/zeroshot/libnss_wrapper.so \
    && test -r /usr/local/lib/zeroshot/libnss_wrapper.so \
    && git_version="$(git --version)" \
    && dpkg --compare-versions "${git_version#git version }" ge 2.47 \
    && rm -rf /var/lib/apt/lists/* /tmp/github-cli

COPY --from=python-runtime /usr/local /usr/local
COPY --from=rust-toolchain /opt/rustup /opt/rustup
COPY --chmod=0755 docker/zeroshot-target/rust-tool.sh /usr/local/libexec/zeroshot-rust-tool
RUN for tool in cargo cargo-clippy cargo-fmt clippy-driver rustc rustdoc rustfmt rustup; do \
        ln -s /usr/local/libexec/zeroshot-rust-tool "/usr/local/bin/$tool"; \
    done \
    && ldconfig

COPY --chmod=0755 docker/zeroshot-target/harness.sh /usr/local/libexec/zeroshot-harness
# `--strict-allow-scripts` fails the install unless every dependency install script is listed:
#   @anthropic-ai/claude-code: postinstall installs the native launcher.
#   esbuild: postinstall downloads/links the platform-specific binary.
#   @google/genai: its preinstall is a no-op but npm still classifies it as an install script.
#   protobufjs: postinstall generates its runtime descriptors.
RUN install -d /opt/zeroshot/bin /opt/zeroshot/harness/lib/node_modules \
    && cp /usr/local/bin/node /opt/zeroshot/bin/node \
    && npm install --global --no-audit --no-fund "npm@${NPM_VERSION}" \
    && npm install --global --prefix /opt/zeroshot/harness --no-audit --no-fund \
        --strict-allow-scripts \
        --allow-scripts=@anthropic-ai/claude-code,esbuild,@google/genai,protobufjs \
        "@github/copilot@${COPILOT_VERSION}" \
        "@openai/codex@${CODEX_VERSION}" \
        "@anthropic-ai/claude-code@${CLAUDE_CODE_VERSION}" \
        "@earendil-works/pi-coding-agent@${PI_VERSION}" \
    && ln -s /opt/zeroshot/harness/lib/node_modules/@openai/codex/node_modules/@openai/codex-linux-*/vendor/*-unknown-linux-musl/bin/codex /opt/zeroshot/bin/codex \
    && test -x /opt/zeroshot/bin/codex \
    && npm cache clean --force \
    && for tool in codex claude copilot pi; do \
        ln -s /usr/local/libexec/zeroshot-harness "/usr/local/bin/$tool"; \
    done
COPY --from=release-assets --chmod=0755 /out/antigravity /usr/local/bin/agy

FROM tooling AS runtime

COPY --from=builder /src/target/release/zeroshot /usr/local/bin/zeroshot
COPY --from=restic-builder /out/restic /usr/local/bin/restic
COPY docker/zeroshot-target/entrypoint.sh /usr/local/bin/zeroshot-target-entrypoint

# The native runtime deliberately retains root so it can isolate node processes.
# Root owns target state; execute-only access lets isolated run UIDs reach their own workspaces.
RUN install -d -m 0711 /var/lib/zeroshot/native-v2 \
    && chmod 0755 /usr/local/bin/zeroshot-target-entrypoint

VOLUME ["/var/lib/zeroshot"]
EXPOSE 8080

ENTRYPOINT ["zeroshot-target-entrypoint"]
CMD ["target", "serve", "--listen", "0.0.0.0:8080", "--public-origin", "http://127.0.0.1:8080", "--storage", "/var/lib/zeroshot/native-v2"]
