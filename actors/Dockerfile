FROM debian:trixie-slim AS build
ARG TARGETARCH
ARG ODIN_VERSION=dev-2026-12
ARG OPM_VERSION=v0.1.0
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl clang git libcurl4-openssl-dev zlib1g-dev \
 && rm -rf /var/lib/apt/lists/*
RUN mkdir /opt/odin \
 && curl -fsSL "https://github.com/odin-lang/Odin/releases/download/${ODIN_VERSION}/odin-linux-${TARGETARCH}-${ODIN_VERSION}.tar.gz" \
  | tar -xz -C /opt/odin --strip-components=1
RUN curl -fsSL "https://raw.githubusercontent.com/zeronsh/opm/${OPM_VERSION}/install.sh" \
  | OPM_VERSION="${OPM_VERSION}" OPM_INSTALL_DIR=/usr/local/bin sh
ENV PATH="/opt/odin:${PATH}"
WORKDIR /src
COPY odin.toml odin.lock ./
COPY actors actors
RUN opm sync --locked \
 && mkdir /out && opm build actors/node --locked -o:speed -out:/out/node

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libcurl4t64 tzdata \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/node /usr/local/bin/node
CMD ["/usr/local/bin/node"]
