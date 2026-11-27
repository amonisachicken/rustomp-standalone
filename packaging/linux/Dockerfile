# SPDX-License-Identifier: GPL-3.0-or-later
#
# Linux development/build image for rustomp-standalone.
#
# The release job uses this image to build the JACK-enabled Linux binary and to
# run the headless/ Xvfb GUI smoke tests. It is intentionally based on Debian
# bookworm with a pinned Rust version so the glibc baseline is predictable.
FROM rust:1.93-bookworm

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
        pkg-config \
        libasound2-dev \
        libjack-jackd2-dev \
        jackd2 \
        libx11-dev \
        libxcb1-dev \
        libxkbcommon-dev \
        libxrandr-dev \
        libxi-dev \
        libxcursor-dev \
        libxcb-render0-dev \
        libxcb-shape0-dev \
        libxcb-xfixes0-dev \
        libgl1-mesa-dev \
        libvulkan-dev \
        mesa-vulkan-drivers \
        libwayland-dev \
        libssl-dev \
        cmake \
        clang \
        ninja-build \
        xvfb \
        x11-utils \
        x11-apps \
        imagemagick \
        alsa-utils \
        && rm -rf /var/lib/apt/lists/*

RUN rustup target list --installed >/dev/null

WORKDIR /work
CMD ["/bin/bash"]
