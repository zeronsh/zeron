FROM debian:trixie-slim AS build
ARG TARGETARCH
ARG ODIN_VERSION=dev-2026-12
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl clang libcurl4-openssl-dev zlib1g-dev \
 && rm -rf /var/lib/apt/lists/*
RUN mkdir /opt/odin \
 && curl -fsSL "https://github.com/odin-lang/Odin/releases/download/${ODIN_VERSION}/odin-linux-${TARGETARCH}-${ODIN_VERSION}.tar.gz" \
  | tar -xz -C /opt/odin --strip-components=1
WORKDIR /src
COPY libs libs
COPY actors actors
COPY apps/demo apps/demo
RUN mkdir /out && /opt/odin/odin build apps/demo -collection:libs=libs -collection:actors=actors -o:speed -out:/out/demo

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libcurl4t64 \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/demo /usr/local/bin/demo
EXPOSE 3000
CMD ["/usr/local/bin/demo"]
