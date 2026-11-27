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

        let mut end = max_len.min(remaining.len());
        while !remaining.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        // If max_len is smaller than the first UTF-8 character, advance by one char to make progress.
        if end == 0 {
            end = remaining.chars().next().map_or(0, char::len_utf8);
        }

        let slice = &remaining[..end];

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
        // 5. Hard break at the validated UTF-8 char boundary
        } else {
            end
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
    let source_label = match req.host.as_deref().filter(|h| !h.is_empty()) {
        Some(h) => format!("{} @ {}", req.source.to_uppercase(), h),
        None => req.source.to_uppercase(),
    };

    // Clean, compact header without cluttering the screen
    let header = format!(
        "{} <b>[{}] {}</b> (<code>{}</code>)",
        icon,
        html_escape(&source_label),
        html_escape(title),
        short_session
    );

    let escaped_message = html_escape(&req.message);
    format!("{header}\n\n{escaped_message}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_notification_with_and_without_host() {
        let base = NotificationRequest {
            source: "agy".to_string(),
            session_id: "70ca591d-d48a".to_string(),
            title: Some("Refactor".to_string()),
            message: "Done".to_string(),
            urgency: "success".to_string(),
            workspace: None,
            host: None,
            metadata: None,
        };
        assert!(format_notification(&base).contains("<b>[AGY] Refactor</b>"));

        let with_host = NotificationRequest {
            host: Some("my-mac".to_string()),
            ..base
        };
        assert!(format_notification(&with_host).contains("<b>[AGY @ my-mac] Refactor</b>"));
    }

    #[test]
    fn test_split_message_utf8_boundary() {
        // 4-byte emoji repeated; max_len=5 lands mid-character
        let text = "😀😀😀";
        let chunks = split_message(text, 5);
        assert_eq!(chunks, vec!["😀", "😀", "😀"]);
        assert_eq!(chunks.concat(), text);
    }
}
