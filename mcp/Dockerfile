# rust-toolchain.toml is excluded by .dockerignore: the image pins its own toolchain here, and rustup would otherwise try to install the file's channel at build time.
FROM rust:1.92-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY sql ./sql
COPY data ./data
RUN cargo build --release --locked --bin flybase-mcp

FROM debian:trixie-slim AS ort-fetch
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl unzip && rm -rf /var/lib/apt/lists/*
RUN set -eu; \
    case "${TARGETARCH:-amd64}" in \
      amd64) \
        URL="https://files.pythonhosted.org/packages/a3/81/55845186c20cba59f614991f4065dea148e48eeb9749893768c85ce64327/onnxruntime-1.32.0-cp312-cp312-manylinux_2_28_x86_64.whl"; \
        SHA256="99e1074c4b2197accd5073052a465361be17b89c093b8ffb6e6bd8f986c52df8"; \
        ;; \
      arm64) \
        URL="https://files.pythonhosted.org/packages/4a/8f/1e43fb994513c7c7a9c6965272ef89d963c1bd4080993a6267bf913701d1/onnxruntime-1.32.0-cp312-cp312-manylinux_2_28_aarch64.whl"; \
        SHA256="e36c187006e7a7c8b8d6d57f1a209dd63f52430dca6c282b177718ad6b841054"; \
        ;; \
      *) echo "unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "$URL" -o /tmp/ort.whl; \
    echo "${SHA256}  /tmp/ort.whl" | sha256sum -c -; \
    unzip -j /tmp/ort.whl 'onnxruntime/capi/libonnxruntime.so.1.32.0' -d /tmp; \
    chmod 0644 /tmp/libonnxruntime.so.1.32.0; \
    rm -f /tmp/ort.whl

FROM debian:trixie-slim
RUN apt-get update && apt-get upgrade -y && apt-get install -y --no-install-recommends ca-certificates curl libstdc++6 && rm -rf /var/lib/apt/lists/*
RUN useradd --system --uid 10001 flybase
COPY --from=build /src/target/release/flybase-mcp /usr/local/bin/flybase-mcp
COPY --from=ort-fetch /tmp/libonnxruntime.so.1.32.0 /usr/local/lib/libonnxruntime.so
USER flybase
EXPOSE 7200
ENV FLYBASE_MCP_BIND=0.0.0.0:7200 RUST_LOG=info ORT_DYLIB_PATH=/usr/local/lib/libonnxruntime.so
HEALTHCHECK --interval=30s --timeout=10s CMD curl -fsS http://127.0.0.1:7200/health | grep -q '"status":"ok"' || exit 1
ENTRYPOINT ["flybase-mcp"]
CMD ["serve"]
