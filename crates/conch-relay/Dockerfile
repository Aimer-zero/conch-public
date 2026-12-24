# Multi-stage minimal static build for conch-relay
# Build from repository root:
#   docker build -f crates/conch-relay/Dockerfile -t conch-relay:latest crates

FROM rust:1.91-alpine AS builder
RUN apk add --no-cache musl-dev
WORKDIR /src

COPY Cargo.toml ./
COPY conch-assist-proto ./conch-assist-proto
COPY conch-relay ./conch-relay
COPY conch-probe ./conch-probe

RUN cargo build --release --bin conch-relay

FROM alpine:3.21
RUN addgroup -S conch && adduser -S -G conch conch
COPY --from=builder /src/target/release/conch-relay /usr/local/bin/conch-relay

USER conch
EXPOSE 8787

# Configure CONCH_RELAY_TOKEN via environment or pass --auth-token at runtime.
ENTRYPOINT ["/usr/local/bin/conch-relay"]
CMD ["--bind", "0.0.0.0:8787", "--max-ttl-secs", "7200"]
