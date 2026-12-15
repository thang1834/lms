FROM rust:1-slim AS build
WORKDIR /app
COPY Cargo.toml ./
COPY src ./src
RUN cargo build --release
FROM debian:bookworm-slim
COPY --from=build /app/target/release/lms-backend /usr/local/bin/lms-backend
EXPOSE 8080
CMD ["lms-backend"]
