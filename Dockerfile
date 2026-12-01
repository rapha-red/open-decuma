# The decuma binary with the web app embedded. Build: docker build -t decuma .
FROM node:22-trixie-slim AS app
WORKDIR /src/app
COPY app/package.json app/package-lock.json ./
RUN npm ci
COPY openapi /src/openapi
COPY app ./
RUN npm run build

FROM rust:1.100-trixie AS build
WORKDIR /src
COPY . .
COPY --from=app /src/app/dist app/dist
# JOBS limits the parallel compile jobs on a small machine (compose: DECUMA_BUILD_JOBS in .env).
ARG JOBS=
RUN if [ -n "$JOBS" ]; then export CARGO_BUILD_JOBS="$JOBS"; fi; DECUMA_REQUIRE_APP=1 cargo build --release --locked -p decuma-server -p decuma-eric-worker

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 decuma && mkdir -p /var/lib/decuma/ablage /var/lib/decuma/elster-journal \
 && chown decuma /var/lib/decuma/ablage /var/lib/decuma/elster-journal \
 && useradd --system --uid 10002 decuma-eric && mkdir /run/decuma-eric && chown decuma-eric /run/decuma-eric
COPY --from=build /src/target/release/decuma /usr/local/bin/decuma
# Loads the library the operator mounts (ADR 0055); it holds nothing of it.
COPY --from=build /src/target/release/decuma-eric-worker /usr/local/bin/decuma-eric-worker
USER decuma
ENV DECUMA_LISTEN=0.0.0.0:8080 DECUMA_STORAGE=file:/var/lib/decuma/ablage
EXPOSE 8080
ENTRYPOINT ["decuma"]
CMD ["serve"]
