FROM debian:trixie-slim AS build
ARG OPM_VERSION=v0.2.0
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl clang git libcurl4-openssl-dev zlib1g-dev \
 && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL "https://raw.githubusercontent.com/zeronsh/opm/${OPM_VERSION}/install.sh" \
  | OPM_VERSION="${OPM_VERSION}" OPM_INSTALL_DIR=/usr/local/bin sh
WORKDIR /src
# Dependencies and the compiler pinned in odin.toml, cached until the lock changes.
COPY odin.toml odin.lock ./
RUN opm sync --locked
COPY actors actors
COPY apps/demo apps/demo
RUN mkdir /out && opm build apps/demo --locked -o:speed -out:/out/demo

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libcurl4t64 \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/demo /usr/local/bin/demo
EXPOSE 3000
CMD ["/usr/local/bin/demo"]
