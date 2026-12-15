# Task runner for the LMS monorepo.
fmt:
    cargo fmt --manifest-path backend/Cargo.toml
lint:
    cargo clippy --manifest-path backend/Cargo.toml -- -D warnings
test:
    cargo test --manifest-path backend/Cargo.toml
    python3 scripts/check_links.py
build:
    cargo build --release --manifest-path backend/Cargo.toml
dev:
    docker compose up --build
