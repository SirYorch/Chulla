# Build: docker build -t chulla-backend .
# Run:   docker run --rm -p 3000:3000 --env-file .env chulla-backend
# Las variables (secretos incluidos) llegan por --env-file; no se copian a la imagen.

FROM rust:bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=build /app/target/release/Chulla /app/chulla
COPY web ./web
ENV BIND_ADDR=0.0.0.0:3000
EXPOSE 3000
CMD ["/app/chulla"]
