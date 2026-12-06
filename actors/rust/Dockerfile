FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY actors/rust actors/rust
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/actors/rust/target \
    cargo build --locked --release --manifest-path actors/rust/Cargo.toml \
 && mkdir /out && cp actors/rust/target/release/node /out/node

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tzdata \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/node /usr/local/bin/node
CMD ["/usr/local/bin/node"]
