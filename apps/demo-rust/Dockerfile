FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY actors/rust actors/rust
COPY apps/demo/index.html apps/demo/counter.html apps/demo/
COPY apps/demo-rust apps/demo-rust
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/apps/demo-rust/target \
    cargo build --locked --release --manifest-path apps/demo-rust/Cargo.toml \
 && mkdir /out && cp apps/demo-rust/target/release/demo /out/demo

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/demo /usr/local/bin/demo
EXPOSE 3000
CMD ["/usr/local/bin/demo"]
