# syntax=docker/dockerfile:1.7
# Orvyn Studio render worker (Rust). Build:
#   docker build -t orvyn-studio .
#   docker build --build-arg WITH_MANIM=1 -t orvyn-studio .   (adds Manim)
# GPU workers (Blender, AI video) build on a CUDA base with Blender and the model installed, and
# set STUDIO_CLASS=gpu, BLENDER_PATH and STUDIO_AI_VIDEO_CMD.
#
# Run it with user namespaces allowed so bubblewrap can sandbox each render, e.g.
#   docker run --security-opt seccomp=unconfined --security-opt apparmor=unconfined \
#     -e STUDIO_KEY=... -v studio-data:/data -p 8090:8090 orvyn-studio

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --bins
# The Orvyn Engine (game thumbnails), at the version this worker is tested with.
ARG ENGINE_REF=v0.1.0
ADD https://github.com/OrvynOS/Engine.git#${ENGINE_REF} /engine-src
RUN rustup target add wasm32-unknown-unknown \
    && cargo build --release --manifest-path /engine-src/Cargo.toml --target wasm32-unknown-unknown

FROM node:24-bookworm-slim AS libs
WORKDIR /libs
COPY web/package.json ./
RUN npm install --omit=dev --no-audit --no-fund
# The Orvyn Engine player (game thumbnails): bundled here, with the wasm from the build stage.
WORKDIR /engine
COPY --from=build /engine-src/player/src ./src
RUN npx --yes esbuild@0.28.2 src/player.ts --bundle --format=esm --platform=browser --target=es2022 --outfile=dist/player.js
COPY --from=build /engine-src/target/wasm32-unknown-unknown/release/orvyn_engine.wasm ./dist/orvyn_engine.wasm

FROM debian:bookworm-slim
ARG WITH_MANIM=0
RUN apt-get update && apt-get install -y --no-install-recommends \
      ffmpeg chromium bubblewrap ca-certificates \
      fonts-dejavu-core fonts-liberation fonts-noto-core fonts-noto-color-emoji fonts-inter fontconfig \
    && if [ "$WITH_MANIM" = "1" ]; then \
         apt-get install -y --no-install-recommends python3 python3-pip python3-dev build-essential pkg-config libcairo2-dev libpango1.0-dev \
         && pip3 install --break-system-packages --no-cache-dir manim; \
       fi \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/orvyn-studio /usr/local/bin/orvyn-studio
COPY --from=libs /libs/node_modules /opt/studio-libs
COPY --from=libs /engine/dist /opt/orvyn-engine
ENV DATA_DIR=/data CHROME_PATH=/usr/bin/chromium STUDIO_LIB_DIR=/opt/studio-libs STUDIO_ENGINE_DIR=/opt/orvyn-engine PORT=8090
RUN useradd --create-home studio && mkdir -p /data && chown studio /data
USER studio
VOLUME /data
EXPOSE 8090
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s CMD ["/bin/sh", "-c", "exec 3<>/dev/tcp/127.0.0.1/${PORT:-8090} && printf 'GET /health HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q '\"ok\":true' <&3"]
CMD ["orvyn-studio"]
