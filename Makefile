SHELL := /bin/bash

SERVICE ?= wallet
VERSION ?= $(shell git describe --always --dirty 2>/dev/null || echo dev)
GATEWAY_PORT ?= 8080
SCHEDULE ?= 5s,5m,30m,2h,5h,10h,10h

.PHONY: build test fmt clippy check secrets keys certs up deploy down restart migrate status logs images

# Build every service binary into target/.
build:
	@cargo build --release --locked --workspace --bins

# Rust quality gates, matching the workspace instructions.
test:
	@cargo test --workspace

fmt:
	@cargo fmt --all

clippy:
	@cargo clippy --workspace --all-targets --locked -- -D warnings

check: fmt clippy test

# Local development credentials. `certs` rotates the dev CA; `secrets` only
# creates missing files and is also called by deploy.sh up.
secrets:
	@./scripts/gen-secrets.sh ensure

keys:
	@./scripts/gen-secrets.sh keys

certs:
	@./scripts/gen-secrets.sh certs

# Build service images without starting the stack.
images:
	@VERSION=$(VERSION) docker compose --profile app build

# Start infrastructure, run each service's migrations, then start the apps.
up:
	@VERSION=$(VERSION) GATEWAY_PORT=$(GATEWAY_PORT) ./scripts/deploy.sh up

deploy: up

down:
	@VERSION=$(VERSION) ./scripts/deploy.sh down

restart:
	@VERSION=$(VERSION) ./scripts/deploy.sh restart

# Run the owning-role migration for SERVICE, in its one-shot container.
migrate:
	@VERSION=$(VERSION) ./scripts/deploy.sh migrate $(SERVICE)

status:
	@VERSION=$(VERSION) ./scripts/deploy.sh status

logs:
	@VERSION=$(VERSION) ./scripts/deploy.sh logs $(SERVICE)
