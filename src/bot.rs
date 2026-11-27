use std::fmt::Write as _;
use std::sync::Arc;
use teloxide::prelude::*;
use teloxide::types::{ParseMode, ReplyParameters};
use teloxide::utils::command::BotCommands;
use tracing::{info, warn};

use crate::config::Config;
use crate::db::Database;
use crate::formatting::html_escape;

mod command_def {
    #![allow(unreachable_code)]
    use teloxide::utils::command::BotCommands;

    #[derive(BotCommands, Clone, Debug)]
    #[command(
        rename_rule = "lowercase",
        description = "These commands are supported:"
    )]
    pub enum Command {
        #[command(description = "Display help and bot instructions")]
        Help,
        #[command(description = "Start the bot")]
        Start,
        #[command(description = "List recent agent sessions")]
        Sessions,
        #[command(
            description = "Select an active agent session (e.g. /select 70ca591d)",
            parse_with = "split"
        )]
        Select { session_id: String },
        #[command(description = "Show current status and targeted session")]
        Status,
        #[command(description = "Clear currently targeted session")]
        Clear,
    }
}

pub use command_def::Command;

fn is_authorised(config: &Config, user_id: i64) -> bool {
    match &config.authorised_users {
        Some(users) => users.contains(&user_id),
        None => true,
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

fn format_source_label(source: &str, host: Option<&str>) -> String {
    match host.filter(|h| !h.is_empty()) {
        Some(h) => format!("{} @ {}", source.to_uppercase(), h),
        None => source.to_uppercase(),
    }
}

async fn wake_up_agent(config: &Config, db: &Database, source: &str, session_id: &str, text: &str) {
    if source != "agy" {
        return;
    }

    let session_host = db.get_session_host(session_id).ok().flatten();
    let remote_host = session_host
        .as_deref()
        .filter(|h| !h.is_empty() && *h != config.local_host);

    let mut cmd = if let Some(host) = remote_host {
        let ssh_target = config.host_ssh_map.get(host).map_or(host, String::as_str);
        info!(
            "Triggering remote wakeup for agy session {} on {} (ssh: {})...",
            session_id, host, ssh_target
        );
        let remote_cmd = format!("~/.local/bin/agent-wakeup {} -", shell_quote(session_id));
        let mut c = tokio::process::Command::new("ssh");
        c.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            ssh_target,
            &remote_cmd,
        ]);
        c
    } else {
        info!(
            "Triggering reactive wakeup for agy session {} via agent-wakeup...",
            session_id
        );
        let wakeup_script = std::env::var("HOME").map_or_else(
            |_| "agent-wakeup".to_string(),
            |h| format!("{h}/.local/bin/agent-wakeup"),
        );
        let mut c = tokio::process::Command::new(&wakeup_script);
        c.arg(session_id).arg("-");
        c
    };

    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            warn!("Failed to execute agent-wakeup: {}", e);
            return;
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        if let Err(e) = stdin.write_all(text.as_bytes()).await {
            warn!("Failed to write reply text to agent-wakeup stdin: {}", e);
        }
    }

    match child.wait_with_output().await {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            info!(
                "Successfully delivered wakeup to session {}: {}",
                session_id,
                stdout.trim()
            );
            // When Herdr injected the message directly, mark inbox consumed on the hub
            // so PreInvocation does not inject the same message a second time.
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(stdout.trim())
                && val
                    .get("method")
                    .and_then(|m| m.as_str())
                    .unwrap_or("")
                    .starts_with("herdr_")
                && let Err(e) = db.mark_session_messages_consumed(session_id)
            {
                warn!("Failed to mark inbox consumed for {}: {}", session_id, e);
            }
        }
        Ok(output) => {
            warn!(
                "agent-wakeup exited with status {:?}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Err(e) => {
            warn!("Failed awaiting agent-wakeup: {}", e);
        }
    }
}

async fn handle_sessions_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    user_id: i64,
) -> ResponseResult<()> {
    match db.list_recent_sessions(10) {
        Ok(sessions) => {
            if sessions.is_empty() {
                bot.send_message(msg.chat.id, "No agent sessions recorded yet.")
                    .await?;
            } else {
                let targeted = db.get_user_target_session(user_id).unwrap_or(None);
                let mut text = String::from("📋 <b>Recent Agent Sessions:</b>\n\n");
                for s in sessions {
                    let is_current = targeted.as_deref() == Some(&s.session_id);
                    let marker = if is_current {
                        " 🎯 <i>(active)</i>"
                    } else {
                        ""
                    };
                    let title = html_escape(s.title.as_deref().unwrap_or("Untitled"));
                    let label = html_escape(&format_source_label(&s.source, s.host.as_deref()));
                    let sid = html_escape(&s.session_id);
                    let last_active = html_escape(&s.last_active_at);
                    let _ = writeln!(
                        text,
                        "• <b>[{label}]</b> {title}\n  <code>{sid}</code>{marker}\n  <i>Last active: {last_active}</i>\n"
                    );
                }
                text.push_str(
                    "To target a session directly: <code>/select &lt;session_id&gt;</code>",
                );
                bot.send_message(msg.chat.id, text)
                    .parse_mode(ParseMode::Html)
                    .await?;
            }
        }
        Err(e) => {
            bot.send_message(msg.chat.id, format!("❌ Error listing sessions: {e}"))
                .await?;
        }
    }
    Ok(())
}

async fn handle_select_command(
    bot: &Bot,
    msg: &Message,
    db: &Database,
    user_id: i64,
    session_id: &str,
) -> ResponseResult<()> {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        bot.send_message(
            msg.chat.id,
            "Please specify a session ID. Example: <code>/select 70ca591d</code>",
        )
        .parse_mode(ParseMode::Html)
        .await?;
        return Ok(());
    }

    match db.list_recent_sessions(50) {
        Ok(sessions) => {
            let matched = sessions
                .iter()
                .find(|s| s.session_id == trimmed || s.session_id.starts_with(trimmed));

            if let Some(target) = matched {
                if let Err(e) = db.set_user_target_session(user_id, &target.session_id) {
                    bot.send_message(msg.chat.id, format!("❌ Database error: {e}"))
                        .await?;
                } else {
                    let title = html_escape(target.title.as_deref().unwrap_or("Untitled"));
                    let label =
                        html_escape(&format_source_label(&target.source, target.host.as_deref()));
                    let sid = html_escape(&target.session_id);
                    bot.send_message(
                        msg.chat.id,
                        format!(
                            "🎯 Targeted session: <b>[{label}]</b> {title}\n<code>{sid}</code>\nAny direct messages will now route to this session."
                        ),
                    )
                    .parse_mode(ParseMode::Html)
                    .await?;
                }
            } else {
                let _ = db.set_user_target_session(user_id, trimmed);
                let escaped = html_escape(trimmed);
                bot.send_message(
                    msg.chat.id,
                    format!(
                        "🎯 Targeted session: <code>{escaped}</code> (session not yet in history)."
                    ),
                )
                .parse_mode(ParseMode::Html)
                .await?;
            }
        }
        Err(e) => {
            bot.send_message(msg.chat.id, format!("❌ Error: {e}"))
                .await?;
        }
    }
    Ok(())
}

pub async fn handle_command(
    bot: Bot,
    msg: Message,
    cmd: Command,
    config: Arc<Config>,
    db: Database,
) -> ResponseResult<()> {
    let Some(user) = msg.from.as_ref() else {
        return Ok(());
    };
    let user_id = user.id.0.cast_signed();

    if !is_authorised(&config, user_id) {
        warn!("Unauthorized command attempt from user ID: {}", user_id);
        bot.send_message(msg.chat.id, "⛔ You are not authorized to use this bot.")
            .await?;
        return Ok(());
    }

    match cmd {
        Command::Start | Command::Help => {
            let desc = html_escape(&Command::descriptions().to_string());
            let help_text = format!(
                "🤖 <b>AgentTelegramBot</b>\n\n\
                 I receive alerts from your AI coding agents (<b>Antigravity</b>, <b>Claude Code</b>, <b>Codex</b>) \
                 and route your replies back to them.\n\n\
                 <b>Commands:</b>\n{desc}\n\n\
                 <b>How to interact:</b>\n\
                 • Simply <b>swipe Reply</b> on any notification to send instructions directly to that session.\n\
                 • Or use <code>/select &lt;session_id&gt;</code> to send commands without replying."
            );
            bot.send_message(msg.chat.id, help_text)
                .parse_mode(ParseMode::Html)
                .await?;
        }
        Command::Sessions => {
            handle_sessions_command(&bot, &msg, &db, user_id).await?;
        }
        Command::Select { session_id } => {
            handle_select_command(&bot, &msg, &db, user_id, &session_id).await?;
        }
        Command::Status => {
            let targeted = db.get_user_target_session(user_id).unwrap_or(None);
            let mut text = String::from("📊 <b>Bot Status</b>\n\n");
            match targeted {
                Some(sid) => {
                    let escaped_sid = html_escape(&sid);
                    let _ = writeln!(
                        text,
                        "🎯 <b>Current Target Session:</b> <code>{escaped_sid}</code>"
                    );
                    if let Ok(unconsumed) = db.get_unconsumed_messages(&sid, false) {
                        let _ = writeln!(
                            text,
                            "📬 <b>Pending Inbound Replies:</b> {}",
                            unconsumed.len()
                        );
                    }
                }
                None => {
                    text.push_str(
                        "🎯 <b>Current Target Session:</b> None (swipe-reply mode active)\n",
                    );
                }
            }
            let bind_addr = html_escape(&config.bind_addr);
            let _ = writeln!(text, "🌐 <b>Local IPC Server:</b> <code>{bind_addr}</code>");
            bot.send_message(msg.chat.id, text)
                .parse_mode(ParseMode::Html)
                .await?;
        }
        Command::Clear => {
            let _ = db.clear_user_target_session(user_id);
            bot.send_message(
                msg.chat.id,
                "Targeted session cleared. Direct messages will prompt for target; swipe-replying will continue to work.",
            )
            .await?;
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
    let Some(user) = msg.from.as_ref() else {
        return Ok(());
    };
    let user_id = user.id.0.cast_signed();

    if !is_authorised(&config, user_id) {
        warn!("Unauthorized message attempt from user ID: {}", user_id);
        return Ok(());
    }

    let Some(text) = msg.text() else {
        return Ok(());
    };

    // 1. Check if user is replying to a previous bot message
    if let Some(reply_to) = msg.reply_to_message() {
        let reply_msg_id = reply_to.id.0;
        match db.get_session_by_telegram_message(reply_msg_id) {
            Ok(Some((session_id, source))) => {
                match db.save_inbox_message(
                    &session_id,
                    &source,
                    user_id,
                    text,
                    true,
                    Some(reply_msg_id),
                ) {
                    Ok(_) => {
                        info!(
                            "Recorded reply to session {} from user {}",
                            session_id, user_id
                        );
                        wake_up_agent(&config, &db, &source, &session_id, text).await;
                        let src = html_escape(&source.to_uppercase());
                        let sid = html_escape(&session_id);
                        bot.send_message(
                            msg.chat.id,
                            format!("⚡ <b>Waking up agent and delivering reply to</b> <code>[{src}] {sid}</code>"),
                        )
                        .parse_mode(ParseMode::Html)
                        .reply_parameters(ReplyParameters::new(msg.id))
                        .await?;
                    }
                    Err(e) => {
                        bot.send_message(msg.chat.id, format!("❌ Failed to store message: {e}"))
                            .await?;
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
                wake_up_agent(&config, &db, source, &session_id, text).await;
                let src = html_escape(&source.to_uppercase());
                let sid = html_escape(&session_id);
                bot.send_message(
                    msg.chat.id,
                    format!("⚡ <b>Waking up agent and delivering message to</b> <code>[{src}] {sid}</code>"),
                )
                .parse_mode(ParseMode::Html)
                .reply_parameters(ReplyParameters::new(msg.id))
                .await?;
            }
            Err(e) => {
                bot.send_message(msg.chat.id, format!("❌ Failed to store message: {e}"))
                    .await?;
            }
        }
        return Ok(());
    }

    // 3. Neither reply nor active target
    bot.send_message(
        msg.chat.id,
        "⚠️ No active agent session selected.\n\n\
         • <b>Swipe Reply</b> on any notification message to reply to that specific session.\n\
         • Or use <code>/select &lt;session_id&gt;</code> or <code>/sessions</code> to choose a session.",
    )
    .parse_mode(ParseMode::Html)
    .await?;

    Ok(())
}
