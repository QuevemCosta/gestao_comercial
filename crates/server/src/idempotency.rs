use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Local;
use gestao_comercial_core::application::error::AppError;
use gestao_comercial_core::infrastructure::auth_store;
use gestao_comercial_core::infrastructure::database::Database;
use gestao_comercial_protocol::ServerEvent;
use serde::Serialize;
use uuid::Uuid;

use crate::error::ApiError;
use crate::AppState;

pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";

pub fn extract_idempotency_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get(IDEMPOTENCY_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

/// Executa uma operação de escrita de forma serializada no único writer do SQLite,
/// com suporte opcional a `Idempotency-Key` e publicação de eventos SSE após o sucesso.
pub async fn run_idempotent_write<T, F>(
    state: &AppState,
    user_id: Uuid,
    idempotency_key: Option<String>,
    endpoint: &'static str,
    success_status: StatusCode,
    operation: F,
) -> Result<Response, ApiError>
where
    T: Serialize + Send + 'static,
    F: FnOnce(&mut Database) -> Result<(T, Vec<ServerEvent>), AppError> + Send + 'static,
{
    let pool = state.pool.clone();
    let events_tx = state.events.clone();
    let now = Local::now().naive_local();

    let (status, json_body, events) = tokio::task::spawn_blocking(move || {
        pool.write_as(user_id, |db| {
            if let Some(ref key) = idempotency_key {
                match auth_store::lookup_idempotency_response(
                    db.connection(),
                    key,
                    user_id,
                    endpoint,
                    now,
                )? {
                    auth_store::IdempotencyLookup::Found { status_code, body } => {
                        let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::OK);
                        return Ok((status, body, Vec::new()));
                    }
                    auth_store::IdempotencyLookup::Conflict => {
                        return Err(AppError::Conflict(
                            "chave de idempotência já utilizada em outra operação".to_owned(),
                        ));
                    }
                    auth_store::IdempotencyLookup::NotFound => {}
                }
            }

            let (payload, events) = operation(db)?;
            let body = serde_json::to_string(&payload)
                .map_err(|err| AppError::Storage(format!("falha ao serializar resposta: {err}")))?;

            if let Some(ref key) = idempotency_key {
                auth_store::save_idempotency_response(
                    db.connection(),
                    key,
                    user_id,
                    endpoint,
                    success_status.as_u16(),
                    &body,
                    now,
                )?;
            }

            Ok((success_status, body, events))
        })
    })
    .await
    .map_err(|err| ApiError::internal(format!("falha na tarefa de escrita: {err}")))?
    .map_err(ApiError::from)?;

    for event in events {
        let _ = events_tx.send(event);
    }

    Ok((
        status,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        json_body,
    )
        .into_response())
}
