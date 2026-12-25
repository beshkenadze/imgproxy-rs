# syntax=docker/dockerfile:1

# The build image of imgproxy: libvips and its dependencies in /opt/imgproxy.
# The Go original at the ported commit builds on the same version.
ARG BASE_IMAGE_VERSION=v4.1.17
ARG RUST_VERSION=1.93.1

FROM rust:${RUST_VERSION}-slim-bookworm AS rust

FROM public.ecr.aws/awsguru/aws-lambda-adapter:1.1.0 AS lambda-adapter

# ==================================================================================================
# Toolchain: CI runs its checks in this stage, and the build stage starts from it

FROM ghcr.io/imgproxy/imgproxy-base:${BASE_IMAGE_VERSION} AS toolchain

# bindgen needs libclang; the base image has only clang-format.
RUN apt-get update \
  && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends libclang-dev \
  && rm -rf /var/lib/apt/lists/*

COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo

# The base image keeps its build settings in /root/.bashrc, which only bash
# reads. Its CFLAGS are left out on purpose: cgo does not pass them to the C
# shim either. LD_LIBRARY_PATH lets tests and doctests find libvips.
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    PKG_CONFIG_LIBDIR=/opt/imgproxy/lib/pkgconfig \
    LD_LIBRARY_PATH=/opt/imgproxy/lib

RUN rustup component add clippy rustfmt

# ==================================================================================================
# Build

FROM toolchain AS build

# The final image has no LD_LIBRARY_PATH: the binary finds libvips by its
# rpath, as the Go binary does (CGO_LDFLAGS of the base image).
ENV RUSTFLAGS="-C link-arg=-Wl,-rpath,/opt/imgproxy/lib"

COPY . .
# target/ gets no cache mount: cargo takes a build for fresh by the file times,
# and the files of another checkout can be older than a cached build. It is
# removed so that the layer cache does not keep it.
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    cargo build --release --locked -p imgproxy-app \
    && cp target/release/imgproxy /opt/imgproxy/bin/imgproxy \
    && rm -rf target

# Remove unnecessary files
RUN rm -rf /opt/imgproxy/lib/pkgconfig /opt/imgproxy/lib/cmake

# ==================================================================================================
# Final image, as in imgproxy

FROM public.ecr.aws/ubuntu/ubuntu:26.04

RUN apt-get update \
  && apt-get upgrade -y \
  && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
  bash \
  ca-certificates \
  libstdc++6 \
  fontconfig-config \
  fonts-dejavu-core \
  media-types \
  libjemalloc2 \
  libtcmalloc-minimal4 \
  && ln -s /usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2 /usr/local/lib/libjemalloc.so \
  && ln -s /usr/lib/$(uname -m)-linux-gnu/libtcmalloc_minimal.so.4 /usr/local/lib/libtcmalloc_minimal.so \
  && rm -rf /var/lib/apt/lists/* \
  && rm -rf /etc/fonts/conf.d/10-sub-pixel-rgb.conf /etc/fonts/conf.d/11-lcdfilter-default.conf

# Remove Pebble. We don't need it, yet scanners may find vulnerabilities in it
RUN rm -rf /usr/bin/pebble /var/lib/pebble

COPY --from=build /opt/imgproxy/bin/imgproxy /opt/imgproxy/bin/
COPY --from=build /opt/imgproxy/lib /opt/imgproxy/lib
COPY --from=build /opt/imgproxy/share/sbom /opt/imgproxy/share/sbom
RUN ln -s /opt/imgproxy/bin/imgproxy /usr/local/bin/imgproxy

# Fail the build if the binary cannot find one of its libraries.
RUN ! ldd /opt/imgproxy/bin/imgproxy | grep "not found"

COPY docker/entrypoint.sh /usr/local/bin/

COPY docker/imgproxy-build-package /usr/local/bin/

# AWS Lambda adapter
COPY --from=lambda-adapter /lambda-adapter /opt/extensions/lambda-adapter

ENV VIPS_WARNING=0
ENV MALLOC_ARENA_MAX=2
ENV FONTCONFIG_PATH="/etc/fonts"
ENV IMGPROXY_MALLOC="malloc"
ENV AWS_LWA_READINESS_CHECK_PATH="/health"
ENV AWS_LWA_INVOKE_MODE="response_stream"
ENV AWS_LWA_ASYNC_INIT="true"

# Disable SVE on ARM64. SVE is slower than NEON on Amazon Graviton 3
ENV VIPS_VECTOR=167772160

RUN groupadd -r imgproxy \
  && useradd -r -u 999 -g imgproxy imgproxy \
  && mkdir -p /var/cache/fontconfig \
  && chmod 777 /var/cache/fontconfig
USER 999

ENTRYPOINT [ "entrypoint.sh" ]
CMD ["imgproxy"]

EXPOSE 8080
