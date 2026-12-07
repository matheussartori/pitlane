# Linux build of Pitlane (.deb and .AppImage), run by scripts/dist.sh linux. Ubuntu 22.04 keeps the
# glibc floor low enough for the AppImage to start on older distributions.
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential pkg-config curl ca-certificates git zip file xz-utils cmake clang libclang-dev \
      libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libxdo-dev libasound2-dev \
    && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://deb.nodesource.com/setup_22.x | bash - && apt-get install -y nodejs && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
# linuxdeploy (the AppImage step) is an AppImage itself; there is no FUSE in a container.
ENV APPIMAGE_EXTRACT_AND_RUN=1
