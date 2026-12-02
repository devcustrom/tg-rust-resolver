# syntax=docker/dockerfile:1
# Статический бинарник: musl, без зависимостей, без рантайма.

FROM rust:1-alpine AS builder
RUN apk add --no-cache musl-dev gcc
WORKDIR /src
COPY Cargo.toml ./
COPY src ./src
RUN cargo build --release && strip target/release/tg-resolver || true

FROM scratch
COPY --from=builder /src/target/release/tg-resolver /usr/local/bin/tg-resolver
ENTRYPOINT ["/usr/local/bin/tg-resolver"]
CMD ["help"]
