# Implements 13:2:7g
# Implements 12:2:1a, 13:6:1a, 13:7:1a, 13:6:5b, 13:6:7 — CPU-only service image: dma-server plus the companion site's static build.
# cargo-chef keeps the dependency builds in their own cached layers, and the build tools are pinned and installed before
# any source, so a code-only change recompiles only the workspace's own crates (13:6:5b).
# Implements 13:6:8a, 13:19:3a: base images are pinned by digest (deploy/bump-base-images.sh) and come from Docker Hub
# by default; deploy/build.sh and deploy/cloudbuild.yaml pass the project's Docker Hub mirror as MIRROR.
ARG MIRROR=docker.io
# rust:1.98-bookworm
FROM ${MIRROR}/library/rust@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e AS chef
ARG CARGO_CHEF_VERSION=0.1.78
RUN cargo install --locked cargo-chef --version "$CARGO_CHEF_VERSION" && rm -rf /usr/local/cargo/registry
WORKDIR /app

# The workspace's manifests reduced to a recipe; it changes only when dependencies do.
FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo chef prepare --recipe-path recipe.json

# Only the recipe, for deploy/cloudbuild.yaml to key the dependency cache by (13:6:5a).
FROM scratch AS recipe
COPY --from=planner /app/recipe.json /recipe.json

FROM chef AS server
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release -p dma-server --recipe-path recipe.json
COPY Cargo.toml Cargo.lock server.json ./
COPY crates crates
# The output leaves target/ and target/ goes in the same step, so the cache export skips the compiled workspace.
RUN cargo test --locked --release -p dma-proto --lib onboarding_edits && \
    cargo build --release -p dma-server && cp target/release/dma-server /usr/local/bin/dma-server && rm -rf target

# trunk, wasm-opt and wasm-bindgen are installed up front, so trunk downloads nothing during the build.
FROM chef AS site
RUN rustup target add wasm32-unknown-unknown
ARG TRUNK_VERSION=0.22.2
RUN cargo install --locked trunk --version "$TRUNK_VERSION" && rm -rf /usr/local/cargo/registry
# trunk's own default wasm-opt, from binaryen's release (where trunk itself would fetch it).
ARG BINARYEN_VERSION=version_131
# 13:19:3a: for the machine building, so the image also builds on arm64 (x86_64 in Cloud Build, as before).
RUN curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/$BINARYEN_VERSION/binaryen-$BINARYEN_VERSION-$(uname -m)-linux.tar.gz" \
      | tar xz -C /opt && ln -s "/opt/binaryen-$BINARYEN_VERSION/bin/wasm-opt" /usr/local/bin/wasm-opt && wasm-opt --version
# The version in Cargo.lock (deploy/cloudbuild.yaml passes it); left unset, trunk downloads its own.
ARG WASM_BINDGEN_VERSION=
RUN if [ -n "$WASM_BINDGEN_VERSION" ]; then \
      cargo install --locked wasm-bindgen-cli --version "$WASM_BINDGEN_VERSION" && rm -rf /usr/local/cargo/registry; fi
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --target wasm32-unknown-unknown -p dma-site --recipe-path recipe.json
COPY Cargo.toml Cargo.lock server.json ./
COPY crates crates
# 13:19:3a: trunk's own arm64 wasm-bindgen needs a newer glibc than bookworm's, so on arm64 (a local build on Apple
# silicon) the Cargo.lock version is built here when no WASM_BINDGEN_VERSION was given. Cloud Build (x86_64) skips it.
RUN if [ "$(uname -m)" != x86_64 ] && ! command -v wasm-bindgen >/dev/null; then \
      cargo install --locked wasm-bindgen-cli --version "$(awk '/^name = "wasm-bindgen"$/{getline; print $3}' Cargo.lock | tr -d '"')"; \
    fi && \
    cd crates/dma-site && trunk build --release && mv dist /site-dist && rm -rf /app/target

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=server /usr/local/bin/dma-server /dma-server
COPY --from=site /site-dist /site
ENV DMA_SITE_DIR=/site
USER nonroot:nonroot
EXPOSE 8080
ENTRYPOINT ["/dma-server"]
