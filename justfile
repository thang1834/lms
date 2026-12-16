# Task runner for the LMS monorepo.
fmt:
    cargo fmt --manifest-path backend/Cargo.toml
lint:
    cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings
test:
    cargo test --manifest-path backend/Cargo.toml
    python3 scripts/check_links.py
build:
    cargo build --release --manifest-path backend/Cargo.toml
dev:
    docker compose up --build
# Seed fictional demo data on backend start (needs SEED_DEMO_PASSWORD
# in the environment; local development / sales demo only).
seed-demo:
    SEED_DEMO_DATA=true cargo run --manifest-path backend/Cargo.toml
