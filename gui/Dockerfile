# Build from the repository root, after `sh gui/fetch-signin.sh`:
#   docker build -f gui/Dockerfile -t fast-anything-gui:dev .

FROM node:26.12.1-bookworm-slim AS node

FROM rust:1.101.0-bookworm AS build
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm
WORKDIR /src
COPY . .
RUN npm ci --ignore-scripts=false && npm run build && npm prune --omit=dev
RUN cargo build --release --locked --manifest-path gui/web/Cargo.toml

# The runtime keeps a Rust toolchain: Fast Anything compiles ports and drivers.
FROM rust:1.101.0-slim-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends git python3 python-is-python3 ca-certificates tini \
 && rm -rf /var/lib/apt/lists/* \
 && git config --system --add safe.directory '*'
COPY --from=node /usr/local/bin/node /usr/local/bin/node
WORKDIR /app
COPY --from=build /src/package.json /src/LICENSE-APACHE /src/LICENSE-MIT /src/README.md ./
COPY --from=build /src/node_modules ./node_modules
COPY --from=build /src/dist ./dist
COPY --from=build /src/bin ./bin
COPY --from=build /src/examples ./examples
COPY --from=build /src/docs ./docs
COPY --from=build /src/skills ./skills
COPY --from=build /src/gui/web/target/release/fast-anything-web /usr/local/bin/
COPY --chmod=755 gui/entrypoint.sh /usr/local/bin/entrypoint.sh

ENV FAST_ANYTHING_CLI=/app/dist/cli.js \
    FA_GUI_BIND=0.0.0.0:8177 \
    FA_GUI_DATA=/data \
    FA_GUI_ROOT=/projects \
    HOME=/data \
    CARGO_HOME=/data/cargo \
    AUTH_USERNAME=admin \
    PUID=99 \
    PGID=100
VOLUME ["/data", "/projects"]
EXPOSE 8177
HEALTHCHECK --interval=30s --timeout=10s --start-period=20s CMD ["fast-anything-web", "health"]
ENTRYPOINT ["tini", "--", "entrypoint.sh"]
CMD ["fast-anything-web"]
