.DEFAULT_GOAL := help

# The tests of the crates that keep data reach Postgres here (make db).
export DATABASE_URL ?= postgres://sokkel:sokkel@127.0.0.1:54331/sokkel

.PHONY: help
help: ## List the targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  make %-17s %s\n", $$1, $$2}'

.PHONY: db
db: ## Start Postgres (127.0.0.1:54331)
	docker compose up -d --wait db

.PHONY: db-stop
db-stop: ## Stop Postgres, keeping its data
	docker compose stop db

.PHONY: fmt
fmt: ## Format the Rust code
	cargo fmt --all

.PHONY: fmt-check
fmt-check: ## Fail when the Rust code is not formatted
	cargo fmt --all -- --check

.PHONY: lint
lint: ## Clippy with warnings denied
	cargo clippy --workspace --all-targets --all-features -- -D warnings

.PHONY: doc
doc: ## Build the documentation with warnings denied (broken links, missing docs)
	RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps

.PHONY: test
test: db ## Every Rust test, doc tests included (the data-keeping crates' need Postgres)
	@scripts/one-at-a-time.sh cargo test --workspace --all-features

.PHONY: web
web: ## Install the web package's dependencies
	cd web && bun install

.PHONY: web-check
web-check: ## Type-check, lint and test @winterop-com/sokkel-api
	cd web && bun run check

.PHONY: versions-check
versions-check: ## Fail unless every crate and sokkel-api carry the workspace's version
	@scripts/versions-check.sh

.PHONY: check
check: versions-check fmt-check lint doc test web-check ## Everything CI runs

.PHONY: template-check
template-check: db ## Make a project from templates/sokkel-app and run its make check (not part of check)
	scripts/test-template.sh
	scripts/test-new-project.sh

.PHONY: template-refresh
template-refresh: ## Write templates/sokkel-app's generated files again (settings examples, API types, locks)
	scripts/refresh-template.sh
