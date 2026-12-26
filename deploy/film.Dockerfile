# Implements 13:14:7j, 13:14:7k — the film worker image: `dma-film` with ffmpeg, zstd and the DejaVu caption font,
# run as the `dma-film` Cloud Run job (`dma-film work`, with the ticket the server dispatched it with). The same image
# runs on CPU or, given an NVIDIA L4 by the job (`DMA_FILM_GPU`), on milestone 10's GPU backend (13:14:10j: the Vulkan
# loader here, the driver, its Vulkan ICD and NVENC mounted by Cloud Run; without an adapter it draws on the CPU).
# Implements 13:14:7l: an x86 image is built for x86-64-v3 (AVX2, FMA), which every GCP x86 host has; `draw::Cpu`
# draws 18 to 22% faster and its frames are the same to the byte (Rust never fuses a multiply-add on its own).
# Implements 13:14:7m: the image is built for linux/amd64 (Cloud Run) and linux/arm64 (Compute Engine c4a, Axion) under
# one tag. The binary is always compiled on the build machine (an arm64 one cross-compiled with Debian's aarch64 gcc,
# for generic aarch64), so only the last stage's package install runs emulated.
# Implements 13:14:7o: `libegl1`, without which NVIDIA's Vulkan driver (`libGLX_nvidia`, mounted by the host) refuses
# to start, so `wgpu` sees no GPU; the same amd64 image runs on Modal (deploy/modal/film.py).
# Implements 13:6:8a: base images come through the project's Docker Hub mirror, pinned by digest (deploy/bump-base-images.sh).
ARG MIRROR=docker.io  # or your registry's Docker Hub mirror
# rust:1.98-bookworm
FROM --platform=$BUILDPLATFORM ${MIRROR}/library/rust@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e AS build
ARG TARGETARCH
WORKDIR /app
RUN if [ "$TARGETARCH" = arm64 ]; then \
      apt-get update && apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu g++-aarch64-linux-gnu \
        libc6-dev-arm64-cross && rm -rf /var/lib/apt/lists/* && rustup target add aarch64-unknown-linux-gnu; \
    fi
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN set -e; \
    case "$TARGETARCH" in \
      amd64) T=x86_64-unknown-linux-gnu; export RUSTFLAGS="-C target-cpu=x86-64-v3" ;; \
      arm64) T=aarch64-unknown-linux-gnu; \
        export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++ \
          AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc ;; \
      *) echo "no film build for $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    cargo build --release -p dma-film --target "$T" && cp "target/$T/release/dma-film" /usr/local/bin/dma-film && rm -rf target

# debian:bookworm-slim
FROM ${MIRROR}/library/debian@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg fonts-dejavu-core zstd ca-certificates libvulkan1 libegl1 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/dma-film /usr/local/bin/dma-film
# 13:14:7q: Cloud Run mounts NVIDIA's libraries (/usr/local/nvidia/lib64, on LD_LIBRARY_PATH) but neither the Vulkan
# ICD file nor GLVND's EGL vendor file, without which the ICD fails its handshake as in 13:14:7o. Both are kept out of
# the loaders' search paths and named only by the GPU job's environment (VK_DRIVER_FILES,
# __EGL_VENDOR_LIBRARY_FILENAMES), so Modal, which mounts its own, and the CPU hosts are unchanged.
RUN mkdir -p /opt/dma-film \
    && printf '%s\n' '{"file_format_version":"1.0.0","ICD":{"library_path":"libGLX_nvidia.so.0","api_version":"1.3"}}' \
      > /opt/dma-film/nvidia_icd.json \
    && printf '%s\n' '{"file_format_version":"1.0.0","ICD":{"library_path":"libEGL_nvidia.so.0"}}' \
      > /opt/dma-film/10_nvidia_egl.json
ENV DMA_FILM_FONT=/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf
RUN useradd --system --create-home film
USER film
WORKDIR /home/film
ENTRYPOINT ["dma-film", "work"]
