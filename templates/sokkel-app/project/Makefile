.DEFAULT_GOAL := help
SHELL := /bin/bash

export DATABASE_URL ?= postgres://app_name:app_name@127.0.0.1:54330/app_name

.PHONY: help
help: ## List the targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F ':.*## ' '{printf "  %-12s %s\n", $$1, $$2}'

.PHONY: db
db: ## Start Postgres (127.0.0.1:54330)
	docker compose up -d --wait db

.PHONY: db-stop
db-stop: ## Stop Postgres, keeping its data
	docker compose stop db

.PHONY: migrate
migrate: db ## Make the database if it is not there and apply the migrations
	cargo run -q -p app-name-server --bin app-name -- migrate

# The API reference is off by default (docs/development.md). This target turns it on.
.PHONY: server
server: export APP_NAME_SERVER__API_REFERENCE ?= true
server: db ## Run the server on 127.0.0.1:8080 (API reference at /api/docs)
	cargo run -p app-name-server --bin app-name -- serve

.PHONY: build
build: ## The web app, then a release binary that serves it at / (target/release/app-name)
	cd web && bun run build
	cargo build --release -p app-name-server --bin app-name

.PHONY: demo
demo: db ## The server and the app on a database of their own (app_name_demo), with a sample account
	./demo/run.sh

.PHONY: observe
observe: ## Start the local telemetry stack: Grafana on http://127.0.0.1:3000, OTLP on 4318
	docker compose --profile observability up -d --wait lgtm
	@echo "Grafana: http://127.0.0.1:3000 (local only, anonymous admin)."
	@echo "Send telemetry with OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318"

.PHONY: observe-down
observe-down: ## Stop the local telemetry stack, keeping what it stored
	docker compose --profile observability rm --stop --force lgtm

.PHONY: fmt
fmt: ## Format the Rust code
	cargo fmt --all

.PHONY: lint
lint: ## Clippy with warnings denied
	cargo clippy --workspace --all-targets -- -D warnings

.PHONY: doc
doc: ## Build the Rust documentation with warnings denied
	RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

.PHONY: test
test: db ## The Rust tests (the server's need Postgres; they take turns with other checkouts')
	@scripts/one-at-a-time.sh cargo test --workspace

.PHONY: examples
examples: ## Write the example settings files from the server's settings
	UPDATE_EXAMPLES=1 cargo test -q -p app-name-server --test config example_files_are_current

.PHONY: api
api: ## Write the OpenAPI document and the web app's generated types
	cargo run -q -p app-name-server --bin app-name -- openapi > web/packages/api/openapi.json
	cd web && bun run api

.PHONY: api-check
api-check: ## Fail when the generated API files are behind the server
	cargo run -q -p app-name-server --bin app-name -- openapi | diff -q - web/packages/api/openapi.json >/dev/null \
		|| (echo "web/packages/api/openapi.json is behind the server: run make api" && exit 1)
	cd web && bun run --silent api-check \
		|| (echo "web/packages/api/src/schema.d.ts is behind openapi.json: run make api" && exit 1)

.PHONY: web
web: ## Install the web packages (needs NODE_AUTH_TOKEN, or gh signed in)
	cd web && NODE_AUTH_TOKEN=$${NODE_AUTH_TOKEN:-$$(gh auth token)} bun install

.PHONY: web-check
web-check: ## Type-check, lint, test and build the web app
	cd web && bun run check && bun run build

.PHONY: check-rust
check-rust: ## The Rust half of check: format, lint, docs, tests
	cargo fmt --all --check
	$(MAKE) lint
	$(MAKE) doc
	$(MAKE) test

.PHONY: check
check: ## Everything CI runs
	$(MAKE) check-rust
	$(MAKE) api-check
	$(MAKE) web-check
