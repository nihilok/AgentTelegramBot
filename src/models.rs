use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationRequest {
    #[serde(default = "default_source")]
    pub source: String,
    pub session_id: String,
    #[serde(default)]
    pub title: Option<String>,
    pub message: String,
    #[serde(default = "default_urgency")]
    pub urgency: String,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
}

fn default_source() -> String {
    "generic".to_string()
}

fn default_urgency() -> String {
    "info".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationResponse {
    pub ok: bool,
    pub telegram_message_id: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub session_id: String,
    pub source: String,
    pub title: Option<String>,
    pub workspace: Option<String>,
    pub host: Option<String>,
    pub last_active_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxMessage {
    pub id: i64,
    pub session_id: String,
    pub source: String,
    pub user_id: i64,
    pub content: String,
    pub is_reply: bool,
    pub reply_to_telegram_msg_id: Option<i32>,
    pub consumed: bool,
    pub created_at: String,
}
