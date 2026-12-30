//! `app-name`: serves the API, migrates the database, grants roles, prints
//! the OpenAPI document and explains its settings.

use std::time::Duration;

use anyhow::Context;
use app_name_server::access::Access;
use app_name_server::config::{self, Settings, TemplateFormat};
use app_name_server::{AppState, api_doc, app, migrate};
use clap::{Parser, Subcommand};
use sokkel_accounts::Email;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Migrate the database and serve (the default).
    Serve {
        /// Where to listen, instead of `server.listen`.
        #[arg(long)]
        addr: Option<String>,
    },
    /// Make the database when it is not there, apply the migrations and
    /// stop.
    Migrate,
    /// Give an account a role: member or admin.
    Grant { email: String, role: String },
    /// Print the OpenAPI document.
    Openapi,
    /// The settings: where each value comes from, and example files.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// List every setting with its value (a secret's redacted) and where it
    /// came from: a default, `.env`, the config file, the secrets directory
    /// or a variable.
    Explain,
    /// Print an example settings file with every setting, its doc, its
    /// variables and its default.
    Template {
        #[arg(value_enum, default_value_t = TemplateFormat::Toml)]
        format: TemplateFormat,
    },
}

/// Make the database `options` names when it is not there.
async fn create_database(options: &PgConnectOptions) -> anyhow::Result<()> {
    use sqlx::ConnectOptions;
    let name = options
        .get_database()
        .context("database.url names no database")?
        .to_owned();
    anyhow::ensure!(
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
        "migrate makes only a database named in lowercase letters, digits and underscores, not {name}"
    );
    let mut admin = options
        .clone()
        .database("postgres")
        .connect()
        .await
        .context("connecting to the database server")?;
    let there: bool = sqlx::query_scalar("select exists(select 1 from pg_database where datname = $1)")
        .bind(&name)
        .fetch_one(&mut admin)
        .await?;
    if !there {
        // The name is checked above: lowercase letters, digits and underscores.
        sqlx::query(sqlx::AssertSqlSafe(format!("create database {name}")))
            .execute(&mut admin)
            .await?;
        println!("made the database {name}");
    }
    Ok(())
}

async fn pool(settings: &Settings) -> anyhow::Result<sqlx::PgPool> {
    PgPoolOptions::new()
        .max_connections(settings.database.max_connections)
        .connect_with(settings.database.connect_options()?)
        .await
        .context("connecting to the database")
}

/// Listens for Ctrl-C, and for SIGTERM, which a container or a service
/// manager sends to stop a program. The future resolves at the first one.
///
/// It listens from the call on, not from the first poll. A signal that
/// comes before that ends the program at once.
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        Ok(async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
        })
    }
    #[cfg(windows)]
    {
        let mut interrupt = tokio::signal::windows::ctrl_c()?;
        Ok(async move {
            let _ = interrupt.recv().await;
        })
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let command = cli.command.unwrap_or(Command::Serve { addr: None });
    // What needs no settings: it runs even when they do not load.
    match command {
        Command::Openapi => {
            println!("{}", api_doc().to_pretty_json()?);
            return Ok(());
        }
        Command::Config { command } => {
            match command {
                ConfigCommand::Explain => {
                    let (builder, sources) = config::builder()?;
                    print!("{}", config::explain(&builder, &sources)?);
                }
                ConfigCommand::Template { format } => print!("{}", config::template(format)),
            }
            return Ok(());
        }
        _ => {}
    }
    let flags = match &command {
        Command::Serve { addr } => config::Flags {
            listen: addr.clone(),
        },
        _ => config::Flags::default(),
    };
    let settings = config::load(&flags)?;
    // The log on stderr, and OTLP export when an endpoint is set; what is
    // still queued is sent when this is dropped, on any way out of main.
    let telemetry = app_name_server::telemetry::init(&settings.telemetry);
    match command {
        Command::Openapi | Command::Config { .. } => {}
        Command::Migrate => {
            create_database(&settings.database.connect_options()?).await?;
            migrate(&pool(&settings).await?).await?;
            println!("migrated");
        }
        Command::Grant { email, role } => {
            let role = Access::parse(&role).context("roles: member, admin")?;
            let state = AppState::new(pool(&settings).await?);
            // An account that exists, whatever version made it.
            let email = Email::parse_stored(&email).context("that is not an email address")?;
            let account = state
                .accounts
                .account_by_email(&email)
                .await?
                .with_context(|| format!("no account has the email {}", email.as_str()))?;
            state.accounts.grant(account.id(), role).await?;
            println!("{} is now {}", email.as_str(), sokkel_accounts::Role::name(role));
        }
        Command::Serve { .. } => {
            let addr = settings.server.listen.clone();
            let db = pool(&settings).await?;
            migrate(&db).await?;
            // Before the port opens: from its first answer on, the server
            // stops cleanly.
            let stop = shutdown_signal()?;
            let listener = tokio::net::TcpListener::bind(&addr).await?;
            if settings.server.api_reference {
                tracing::info!("listening on http://{addr} (API reference at /api/docs)");
            } else {
                tracing::info!("listening on http://{addr}");
            }
            let state = AppState::new(db).with_server(&settings.server);
            let live = state.live.clone();
            let feeds = state.live.clone();
            let limit = Duration::from_secs(settings.server.stop_seconds);
            // Tells the time limit that the stop started.
            let (started, stop_started) = tokio::sync::oneshot::channel::<()>();
            let served = axum::serve(listener, app(state))
                .with_graceful_shutdown(async move {
                    stop.await;
                    // Open live feeds close (1001, `closing`), so the apps
                    // reconnect to the next server rather than hold this one.
                    live.close();
                    let _ = started.send(());
                })
                .into_future();
            tokio::select! {
                // The server does not wait for the live feeds, so this does:
                // each one sends its close frame first.
                served = async {
                    served.await?;
                    feeds.drained().await;
                    anyhow::Ok(())
                } => served?,
                // A connection that does not end must not hold the stop
                // (`server.stop_seconds`). The return from main cuts it.
                () = async {
                    let _ = stop_started.await;
                    tokio::time::sleep(limit).await;
                } => tracing::warn!(
                    "connections were still open {} s after the stop signal: the server stops now",
                    limit.as_secs()
                ),
            }
        }
    }
    telemetry.shutdown();
    Ok(())
}
