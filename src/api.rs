use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use serde::Deserialize;
use teloxide::prelude::*;
use teloxide::types::{ChatId, ParseMode};
use tracing::{error, info, warn};

use crate::db::Database;
use crate::formatting::{TELEGRAM_MAX_MESSAGE_LENGTH, format_notification, split_message};
use crate::models::{NotificationRequest, NotificationResponse};

#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub bot: Bot,
    pub default_chat_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct InboxQuery {
    #[serde(default)]
    pub consume: Option<bool>,
}

pub fn create_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health_check))
        .route("/notify", post(handle_notify))
        .route("/ping", post(handle_notify))
        .route("/sessions", get(list_sessions))
        .route("/inbox/{session_id}", get(get_inbox))
        .route("/inbox/{session_id}/ack", post(ack_inbox))
        .with_state(state)
}

async fn health_check() -> impl IntoResponse {
    (StatusCode::OK, Json(serde_json::json!({"status": "ok"})))
}

async fn handle_notify(
    State(state): State<AppState>,
    Json(payload): Json<NotificationRequest>,
) -> Result<Json<NotificationResponse>, (StatusCode, Json<NotificationResponse>)> {
    let Some(target_chat) = state.default_chat_id else {
        let err = "No default_chat_id configured and no active user available".to_string();
        error!("{}", err);
        return Err((
            StatusCode::BAD_REQUEST,
            Json(NotificationResponse {
                ok: false,
                telegram_message_id: None,
                error: Some(err),
            }),
        ));
    };

    // Upsert session in db
    if let Err(e) = state.db.upsert_session(
        &payload.session_id,
        &payload.source,
        payload.title.as_deref(),
        payload.workspace.as_deref(),
        payload.host.as_deref(),
    ) {
        warn!("Failed to upsert session in DB: {}", e);
    }

    let formatted = format_notification(&payload);
    let chunks = split_message(&formatted, TELEGRAM_MAX_MESSAGE_LENGTH);

    let mut last_msg_id = None;

    for (i, chunk) in chunks.iter().enumerate() {
        let send_res = state
            .bot
            .send_message(ChatId(target_chat), chunk)
            .parse_mode(ParseMode::Html)
            .await;

        let sent_msg = match send_res {
            Ok(msg) => msg,
            Err(e) => {
                warn!(
                    "Failed to send HTML message chunk, falling back to plain text: {}",
                    e
                );
                match state.bot.send_message(ChatId(target_chat), chunk).await {
                    Ok(msg) => msg,
                    Err(e2) => {
                        error!("Failed to send notification message to Telegram: {}", e2);
                        return Err((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(NotificationResponse {
                                ok: false,
                                telegram_message_id: None,
                                error: Some(format!("Telegram error: {e2}")),
                            }),
                        ));
                    }
                }
            }
        };

        // If this is the last chunk, record the message id for reply routing
        if i == chunks.len() - 1 {
            let msg_id = sent_msg.id.0;
            last_msg_id = Some(msg_id);

            if let Err(e) = state.db.save_message_mapping(
                msg_id,
                target_chat,
                &payload.session_id,
                &payload.source,
            ) {
                error!("Failed to save message mapping: {}", e);
            }
        }
    }

    info!(
        "Sent {} notification for session {} (Telegram Msg ID: {:?})",
        payload.source, payload.session_id, last_msg_id
    );

    Ok(Json(NotificationResponse {
        ok: true,
        telegram_message_id: last_msg_id,
        error: None,
    }))
}

async fn list_sessions(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.list_recent_sessions(20) {
        Ok(sessions) => (
            StatusCode::OK,
            Json(serde_json::json!({ "sessions": sessions })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        ),
    }
}

async fn get_inbox(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Query(query): Query<InboxQuery>,
) -> impl IntoResponse {
    let mark_consumed = query.consume.unwrap_or(false);
    match state.db.get_unconsumed_messages(&session_id, mark_consumed) {
        Ok(messages) => (
            StatusCode::OK,
            Json(serde_json::json!({ "messages": messages })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        ),
    }
}

async fn ack_inbox(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> impl IntoResponse {
    // Calling get_unconsumed_messages with mark_consumed = true clears them
    match state.db.get_unconsumed_messages(&session_id, true) {
        Ok(messages) => (
            StatusCode::OK,
            Json(serde_json::json!({ "acked_count": messages.len() })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        ),
    }
}
