use std::sync::Arc;
use teloxide::prelude::*;
use teloxide::types::{ParseMode, ReplyParameters};
use teloxide::utils::command::BotCommands;
use tracing::{info, warn};

use crate::config::Config;
use crate::db::Database;

#[derive(BotCommands, Clone, Debug)]
#[command(rename_rule = "lowercase", description = "These commands are supported:")]
pub enum Command {
    #[command(description = "Display help and bot instructions")]
    Help,
    #[command(description = "Start the bot")]
    Start,
    #[command(description = "List recent agent sessions")]
    Sessions,
    #[command(description = "Select an active agent session (e.g. /select 70ca591d)", parse_with = "split")]
    Select { session_id: String },
    #[command(description = "Show current status and targeted session")]
    Status,
    #[command(description = "Clear currently targeted session")]
    Clear,
}

fn is_authorised(config: &Config, user_id: i64) -> bool {
    match &config.authorised_users {
        Some(users) => users.contains(&user_id),
        None => true,
    }
}

async fn wake_up_agent(source: &str, session_id: &str, text: &str) {
    if source == "agy" {
        info!("Triggering reactive wakeup for agy session {} via agent-wakeup...", session_id);
        let wakeup_script = std::env::var("HOME")
            .map(|h| format!("{}/.local/bin/agent-wakeup", h))
            .unwrap_or_else(|_| "agent-wakeup".to_string());

        let mut cmd = tokio::process::Command::new(&wakeup_script);
        cmd.arg(session_id)
            .arg(text);

        match cmd.output().await {
            Ok(output) if output.status.success() => {
                info!(
                    "Successfully delivered wakeup to session {}: {}",
                    session_id,
                    String::from_utf8_lossy(&output.stdout).trim()
                );
            }
            Ok(output) => {
                warn!(
                    "agent-wakeup exited with status {:?}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            Err(e) => {
                warn!("Failed to execute agent-wakeup: {}", e);
            }
        }
    }
}

pub async fn handle_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    config: Arc<Config>,
    db: Database,
) -> ResponseResult<()> {
    let user_id = match msg.from.as_ref() {
        Some(u) => u.id.0 as i64,
        None => return Ok(()),
    };

    if !is_authorised(&config, user_id) {
        warn!("Unauthorized command attempt from user ID: {}", user_id);
        bot.send_message(msg.chat.id, "⛔ You are not authorized to use this bot.")
            .await?;
        return Ok(());
    }

    match cmd {
        Command::Start | Command::Help => {
            let help_text = format!(
                "🤖 *AgentTelegramBot*\n\n\
                 I receive alerts from your AI coding agents (*Antigravity*, *Claude Code*, *Codex*) \
                 and route your replies back to them.\n\n\
                 *Commands:*\n{}\n\n\
                 *How to interact:*\n\
                 • Simply *swipe Reply* on any notification to send instructions directly to that session.\n\
                 • Or use `/select <session_id>` to send commands without replying.",
                Command::descriptions()
            );
            bot.send_message(msg.chat.id, help_text)
                .parse_mode(ParseMode::Markdown)
                .await?;
        }
        Command::Sessions => {
            match db.list_recent_sessions(10) {
                Ok(sessions) => {
                    if sessions.is_empty() {
                        bot.send_message(msg.chat.id, "No agent sessions recorded yet.")
                            .await?;
                    } else {
                        let targeted = db.get_user_target_session(user_id).unwrap_or(None);
                        let mut text = String::from("📋 *Recent Agent Sessions:*\n\n");
                        for s in sessions {
                            let is_current = targeted.as_deref() == Some(&s.session_id);
                            let marker = if is_current { " 🎯 *(active)*" } else { "" };
                            let title = s.title.as_deref().unwrap_or("Untitled");
                            text.push_str(&format!(
                                "• *[{}]* {}\n  `{}`{}\n  _Last active: {}_\n\n",
                                s.source.to_uppercase(),
                                title,
                                s.session_id,
                                marker,
                                s.last_active_at
                            ));
                        }
                        text.push_str("To target a session directly: `/select <session_id>`");
                        bot.send_message(msg.chat.id, text)
                            .parse_mode(ParseMode::Markdown)
                            .await?;
                    }
                }
                Err(e) => {
                    bot.send_message(msg.chat.id, format!("❌ Error listing sessions: {}", e))
                        .await?;
                }
            }
        }
        Command::Select { session_id } => {
            let trimmed = session_id.trim();
            if trimmed.is_empty() {
                bot.send_message(msg.chat.id, "Please specify a session ID. Example: `/select 70ca591d`")
                    .parse_mode(ParseMode::Markdown)
                    .await?;
                return Ok(());
            }

            // Verify or find prefix match
            match db.list_recent_sessions(50) {
                Ok(sessions) => {
                    let matched = sessions
                        .iter()
                        .find(|s| s.session_id == trimmed || s.session_id.starts_with(trimmed));

                    if let Some(target) = matched {
                        if let Err(e) = db.set_user_target_session(user_id, &target.session_id) {
                            bot.send_message(msg.chat.id, format!("❌ Database error: {}", e)).await?;
                        } else {
                            let title = target.title.as_deref().unwrap_or("Untitled");
                            bot.send_message(
                                msg.chat.id,
                                format!("🎯 Targeted session: *[{}]* {}\n`{}`\nAny direct messages will now route to this session.",
                                    target.source.to_uppercase(), title, target.session_id)
                            )
                            .parse_mode(ParseMode::Markdown)
                            .await?;
                        }
                    } else {
                        // Still allow setting manually in case it's newly spawned
                        let _ = db.set_user_target_session(user_id, trimmed);
                        bot.send_message(
                            msg.chat.id,
                            format!("🎯 Targeted session: `{}` (session not yet in history).", trimmed)
                        )
                        .parse_mode(ParseMode::Markdown)
                        .await?;
                    }
                }
                Err(e) => {
                    bot.send_message(msg.chat.id, format!("❌ Error: {}", e)).await?;
                }
            }
        }
        Command::Status => {
            let targeted = db.get_user_target_session(user_id).unwrap_or(None);
            let mut text = String::from("📊 *Bot Status*\n\n");
            match targeted {
                Some(sid) => {
                    text.push_str(&format!("🎯 *Current Target Session:* `{}`\n", sid));
                    if let Ok(unconsumed) = db.get_unconsumed_messages(&sid, false) {
                        text.push_str(&format!("📬 *Pending Inbound Replies:* {}\n", unconsumed.len()));
                    }
                }
                None => {
                    text.push_str("🎯 *Current Target Session:* None (swipe-reply mode active)\n");
                }
            }
            text.push_str(&format!("🌐 *Local IPC Server:* `{}`\n", config.bind_addr));
            bot.send_message(msg.chat.id, text)
                .parse_mode(ParseMode::Markdown)
                .await?;
        }
        Command::Clear => {
            let _ = db.clear_user_target_session(user_id);
            bot.send_message(
                msg.chat.id,
                "Targeted session cleared. Direct messages will prompt for target; swipe-replying will continue to work."
            ).await?;
        }
    }
    Ok(())
}

pub async fn handle_message(
    bot: Bot,
    msg: Message,
    config: Arc<Config>,
    db: Database,
) -> ResponseResult<()> {
    let user_id = match msg.from.as_ref() {
        Some(u) => u.id.0 as i64,
        None => return Ok(()),
    };

    if !is_authorised(&config, user_id) {
        warn!("Unauthorized message attempt from user ID: {}", user_id);
        return Ok(());
    }

    let text = match msg.text() {
        Some(t) => t,
        None => return Ok(()),
    };

    // 1. Check if user is replying to a previous bot message
    if let Some(reply_to) = msg.reply_to_message() {
        let reply_msg_id = reply_to.id.0;
        match db.get_session_by_telegram_message(reply_msg_id) {
            Ok(Some((session_id, source))) => {
                match db.save_inbox_message(&session_id, &source, user_id, text, true, Some(reply_msg_id)) {
                    Ok(_) => {
                        info!("Recorded reply to session {} from user {}", session_id, user_id);
                        wake_up_agent(&source, &session_id, text).await;
                        bot.send_message(
                            msg.chat.id,
                            format!("⚡ *Waking up agent and delivering reply to* `[{}] {}`", source.to_uppercase(), session_id),
                        )
                        .parse_mode(ParseMode::Markdown)
                        .reply_parameters(ReplyParameters::new(msg.id))
                        .await?;
                    }
                    Err(e) => {
                        bot.send_message(msg.chat.id, format!("❌ Failed to store message: {}", e)).await?;
                    }
                }
                return Ok(());
            }
            Ok(None) => {
                // Not linked to a known session message
            }
            Err(e) => {
                warn!("DB error finding session: {}", e);
            }
        }
    }

    // 2. Check if user has an active targeted session
    if let Ok(Some(session_id)) = db.get_user_target_session(user_id) {
        let source = "agy";
        match db.save_inbox_message(&session_id, source, user_id, text, false, None) {
            Ok(_) => {
                wake_up_agent(source, &session_id, text).await;
                bot.send_message(
                    msg.chat.id,
                    format!("⚡ *Waking up agent and delivering message to* `[{}] {}`", source.to_uppercase(), session_id),
                )
                .parse_mode(ParseMode::Markdown)
                .reply_parameters(ReplyParameters::new(msg.id))
                .await?;
            }
            Err(e) => {
                bot.send_message(msg.chat.id, format!("❌ Failed to store message: {}", e)).await?;
            }
        }
        return Ok(());
    }

    // 3. Neither reply nor active target
    bot.send_message(
        msg.chat.id,
        "⚠️ No active agent session selected.\n\n\
         • *Swipe Reply* on any notification message to reply to that specific session.\n\
         • Or use `/select <session_id>` or `/sessions` to choose a session.",
    )
    .parse_mode(ParseMode::Markdown)
    .await?;

    Ok(())
}
