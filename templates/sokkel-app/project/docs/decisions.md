# Decisions

What was decided, and why. Newest last.

## Started from the sokkel template

The project was made with the sokkel template (`scripts/new-project.sh`), so it starts with what
every product needs and none should write again: accounts (`sokkel-accounts`), errors as problems
with stable codes (`sokkel-problems`), typed settings from files and the environment
(`sokkel-settings`), telemetry over OpenTelemetry (`sokkel-telemetry`), an API described with
OpenAPI and a typed client generated from it, and a web app on sokkel-ui. The rules live in a
domain crate with no I/O, and Postgres is the one database, tested for real (`#[sqlx::test]`).

Notes are the example resource: they show the path from a rule to a page. Replace them with the
first resource of your own, keeping the shape.
