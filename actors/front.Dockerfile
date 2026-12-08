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
# zsp's front, as zsp ships it: the relay's public entry, in front of the actors (node.Dockerfile).
RUN mkdir /out && opm build .opm/libs/zsp/relay/rivet/front --locked -o:speed -out:/out/front

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libcurl4t64 tzdata \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/front /usr/local/bin/front
CMD ["/usr/local/bin/front"]
