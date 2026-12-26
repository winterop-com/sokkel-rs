# Decisions

What was decided, and why. Newest last.

## Started from the sokkel template

The project was made with the sokkel template (`scripts/new-project.sh`). Thus it starts with what
every product needs and none should write again:

- accounts (`sokkel-accounts`)
- errors as problems with stable codes (`sokkel-problems`)
- typed settings from files and the environment (`sokkel-settings`)
- telemetry over OpenTelemetry (`sokkel-telemetry`)
- an API described with OpenAPI, and a typed client generated from it
- a web app on sokkel-ui

The rules are in a domain crate with no I/O. Postgres is the one database, and the tests use a real
one (`#[sqlx::test]`).

Notes are the example resource: they show the path from a rule to a page. Replace them with the
first resource of your own, and keep the shape.
