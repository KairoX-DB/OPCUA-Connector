# syntax=docker/dockerfile:1
FROM node:24-bookworm-slim AS ui
WORKDIR /src/ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui/ ./
RUN npm run build

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY --from=ui /src/ui/dist ./ui/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
 && cp target/release/kairox-opcua /usr/local/bin/kairox-opcua

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data kairox \
 && install -d -o kairox -g kairox -m 0750 /data
# Only used when KairoX has a certificate from a public authority.
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /usr/local/bin/kairox-opcua /usr/bin/kairox-opcua
ENV KAIROX_OPCUA_DATA=/data
USER kairox
VOLUME ["/data"]
EXPOSE 8085
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s CMD ["kairox-opcua", "health"]
ENTRYPOINT ["/usr/bin/kairox-opcua"]
