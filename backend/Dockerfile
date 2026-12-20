# Base images are pinned by multi-arch manifest digest (Scorecard
# Pinned-Dependencies). Dependabot's docker ecosystem proposes digest
# updates weekly; to refresh manually, read Docker-Content-Digest from
# the registry manifest for the tag and update the digest below.
FROM rust:1-slim@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
# Migrations are embedded with include_str!, so they must be in the build
# context next to src/ or compilation fails.
COPY migrations ./migrations
RUN cargo build --release --locked
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
# Run as an unprivileged user; the binary needs no writable paths
# (migrations are embedded, state lives in PostgreSQL).
RUN groupadd --system lms && useradd --system --gid lms --no-create-home lms \
    && mkdir -p /var/lib/lms && chown lms:lms /var/lib/lms
COPY --from=build /app/target/release/lms-backend /usr/local/bin/lms-backend
USER lms
EXPOSE 8080
CMD ["lms-backend"]
