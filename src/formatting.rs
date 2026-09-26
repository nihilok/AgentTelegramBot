use crate::models::NotificationRequest;

pub const TELEGRAM_MAX_MESSAGE_LENGTH: usize = 4000;

/// Splits a long message into chunks that respect Telegram's message size limit.
pub fn split_message(text: &str, max_len: usize) -> Vec<String> {
    if text.len() <= max_len {
        return vec![text.to_string()];
    }

    let mut chunks = Vec::new();
    let mut remaining = text;

    while !remaining.is_empty() {
        if remaining.len() <= max_len {
            chunks.push(remaining.to_string());
            break;
        }

        let slice = &remaining[..max_len];

        // 1. Try to split at paragraph boundary (\n\n)
        let split_pos = if let Some(pos) = slice.rfind("\n\n") {
            pos + 2
        // 2. Try newline (\n)
        } else if let Some(pos) = slice.rfind('\n') {
            pos + 1
        // 3. Try sentence boundary (. )
        } else if let Some(pos) = slice.rfind(". ") {
            pos + 2
        // 4. Try whitespace
        } else if let Some(pos) = slice.rfind(' ') {
            pos + 1
        // 5. Hard break at UTF-8 char boundary
        } else {
            let mut byte_pos = max_len;
            while !remaining.is_char_boundary(byte_pos) && byte_pos > 0 {
                byte_pos -= 1;
            }
            if byte_pos == 0 {
                byte_pos = max_len;
            }
            byte_pos
        };

        let (chunk, rest) = remaining.split_at(split_pos);
        chunks.push(chunk.to_string());
        remaining = rest;
    }

    chunks
}

pub fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn format_notification(req: &NotificationRequest) -> String {
    let icon = match req.urgency.to_lowercase().as_str() {
        "alert" | "error" | "critical" => "🚨",
        "action_required" | "ask" | "question" => "🔔",
        "success" | "done" => "✅",
        _ => "ℹ️",
    };

    let short_session = if req.session_id.len() > 8 {
        &req.session_id[..8]
    } else {
        &req.session_id
    };

    let title = req.title.as_deref().unwrap_or("Session");

    // Clean, compact header without cluttering the screen
    let header = format!(
        "{} <b>[{}] {}</b> (<code>{}</code>)",
        icon,
        html_escape(&req.source.to_uppercase()),
        html_escape(title),
        short_session
    );

    let escaped_message = html_escape(&req.message);
    format!("{}\n\n{}", header, escaped_message)
}
