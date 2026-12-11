FROM rust:1.100.1-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock LICENSE ./
COPY src ./src
COPY web ./web
RUN cargo build --release --locked

COPY docker/healthcheck.rs ./
RUN rustc -O -C strip=symbols healthcheck.rs -o /app/healthcheck && mkdir /runtime-data

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:46bae1955087b0be4992274c775bbc94896c664fad4a45c0ab0cbbb6d4cf47ea
COPY --from=build /app/target/release/dockodds /usr/local/bin/dockodds
COPY --from=build /app/healthcheck /usr/local/bin/healthcheck
COPY --from=build --chown=10001:10001 /runtime-data /data
USER 10001:10001
ENV APP_BIND=0.0.0.0:8080 APP_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s CMD ["/usr/local/bin/healthcheck"]
ENTRYPOINT ["/usr/local/bin/dockodds"]
