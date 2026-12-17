FROM rust:1.100.1-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock LICENSE ./
COPY src ./src
COPY web ./web
RUN cargo build --release --locked

COPY docker/healthcheck.rs ./
RUN rustc -O -C strip=symbols healthcheck.rs -o /app/healthcheck && mkdir /runtime-data

# trivy:ignore:AVD-DS-0002 -- entrypoint.sh fixes root-owned PaaS /data mounts then drops to UID/GID 10001 via setpriv; compose.yaml runs directly as 10001:10001.
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get upgrade -y --no-install-recommends \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/dockodds /usr/local/bin/dockodds
COPY --from=build /app/healthcheck /usr/local/bin/healthcheck
COPY docker/entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 0755 /usr/local/bin/entrypoint.sh
COPY --from=build --chown=10001:10001 /runtime-data /data
ENV APP_BIND=0.0.0.0:8080 APP_DATA_DIR=/data
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s CMD ["/usr/local/bin/healthcheck"]
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
