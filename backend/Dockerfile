FROM rust:1-slim AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
# Migrations are embedded with include_str!, so they must be in the build
# context next to src/ or compilation fails.
COPY migrations ./migrations
RUN cargo build --release --locked
FROM debian:bookworm-slim
# Run as an unprivileged user; the binary needs no writable paths
# (migrations are embedded, state lives in PostgreSQL).
RUN groupadd --system lms && useradd --system --gid lms --no-create-home lms \
    && mkdir -p /var/lib/lms && chown lms:lms /var/lib/lms
COPY --from=build /app/target/release/lms-backend /usr/local/bin/lms-backend
USER lms
EXPOSE 8080
CMD ["lms-backend"]
