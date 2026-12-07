# Windows build of Pitlane (NSIS installer), cross-compiled by scripts/dist.sh win with cargo-xwin:
# clang-cl + lld-link against the MSVC CRT and Windows SDK that xwin downloads. Building with it
# accepts the Microsoft licence for those files (XWIN_ACCEPT_LICENSE), as for Amity's Windows build.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential pkg-config curl ca-certificates git zip file cmake ninja-build \
      clang-19 lld-19 llvm-19 libclang-19-dev nsis \
      libayatana-appindicator3-dev \
    # (the Tauri CLI looks for an appindicator on the build machine whenever the tray is on)
    && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://deb.nodesource.com/setup_22.x | bash - && apt-get install -y nodejs && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable \
    && rustup target add x86_64-pc-windows-msvc \
    && cargo install --locked cargo-xwin
# The MSVC STL that xwin brings refuses a clang older than 19 (Ubuntu's default is 18).
ENV PATH=/usr/lib/llvm-19/bin:$PATH LIBCLANG_PATH=/usr/lib/llvm-19/lib
ENV XWIN_ACCEPT_LICENSE=1 XWIN_ARCH=x86_64
