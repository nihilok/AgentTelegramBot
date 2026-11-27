mod api;
mod bot;
mod config;
mod db;
mod formatting;
mod models;

use std::sync::Arc;
use teloxide::prelude::*;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::api::{AppState, create_router};
use crate::bot::{Command, handle_command, handle_message};
use crate::config::Config;
use crate::db::Database;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Load .env if present
    dotenvy::dotenv().ok();

    // Initialize logging
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    info!("Starting AgentTelegramBot...");

    let config = match Config::from_env() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("Configuration Error: {e}");
            eprintln!(
                "\nPlease ensure required environment variables are set (TELOXIDE_TOKEN, AUTHORISED_USERS)."
            );
            std::process::exit(1);
        }
    };

    if let Some(users) = &config.authorised_users {
        info!("Access control enabled: {} authorised user(s)", users.len());
    } else {
        warn!(
            "Access control disabled: bot is open to all Telegram users (AUTHORISED_USERS not set)"
        );
    }

    // Open SQLite database
    info!("Opening database at {:?}", config.db_path);
    let db = match Database::open(&config.db_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database Error: {e}");
            std::process::exit(1);
        }
    };

    let bot = Bot::new(&config.bot_token);

    // Verify Telegram identity
    match bot.get_me().await {
        Ok(me) => {
            info!("Telegram bot authenticated as @{}", me.username());
        }
        Err(err) => {
            warn!("Failed to get bot identity from Telegram: {}", err);
        }
    }

    // Start local Axum HTTP server for agent IPC
    let app_state = AppState {
        db: db.clone(),
        bot: bot.clone(),
        default_chat_id: config.default_chat_id,
    };

    let router = create_router(app_state);
    let bind_addr = config.bind_addr.clone();

    info!("Starting local HTTP IPC server on http://{}...", bind_addr);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router).await {
            error!("HTTP server encountered error: {}", e);
        }
    });

    // Telegram Bot Dispatcher
    let handler = Update::filter_message()
        .branch(
            dptree::entry()
                .filter_command::<Command>()
                .endpoint(handle_command),
        )
        .branch(
            dptree::entry()
                .filter(|msg: Message| msg.text().is_some())
                .endpoint(handle_message),
        );

    info!("AgentTelegramBot is listening for messages. Press Ctrl+C to stop.");

    Dispatcher::builder(bot, handler)
        .dependencies(dptree::deps![config, db])
        .enable_ctrlc_handler()
        .build()
        .dispatch()
        .await;

    Ok(())
}
