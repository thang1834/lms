FROM rust:1-slim AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
# Migrations are embedded with include_str!, so they must be in the build
# context next to src/ or compilation fails.
COPY migrations ./migrations
RUN cargo build --release --locked
FROM debian:bookworm-slim
COPY --from=build /app/target/release/lms-backend /usr/local/bin/lms-backend
EXPOSE 8080
CMD ["lms-backend"]
