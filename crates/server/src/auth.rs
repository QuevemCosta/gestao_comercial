use axum::async_trait;
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use chrono::Local;
use gestao_comercial_core::domain::user::Actor;
use gestao_comercial_core::infrastructure::auth_store;
use gestao_comercial_protocol::Role;

use crate::error::ApiError;
use crate::AppState;

/// Extrator Axum que exige sessão autenticada (`Authorization: Bearer <token>` ou `?token=<token>`).
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub actor: Actor,
    pub raw_token: String,
}

impl AuthUser {
    /// Exige que o usuário autenticado possua ao menos o papel `required`.
    pub fn require_role(&self, required: Role) -> Result<(), ApiError> {
        if self.actor.has_role(required) {
            Ok(())
        } else {
            Err(ApiError::forbidden(format!(
                "permissão insuficiente: esta operação exige perfil '{}' ou superior",
                required.label()
            )))
        }
    }
}

#[async_trait]
impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = extract_token(parts)
            .ok_or_else(|| ApiError::unauthorized("token de autenticação ausente"))?;

        let pool = state.pool.clone();
        let token_clone = token.clone();
        let now = Local::now().naive_local();

        let actor = tokio::task::spawn_blocking(move || {
            pool.read(|db| auth_store::authenticate_token(db.connection(), &token_clone, now))
        })
        .await
        .map_err(|err| ApiError::internal(format!("falha na tarefa de autenticação: {err}")))?
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unauthorized("sessão inválida ou expirada"))?;

        Ok(Self {
            actor,
            raw_token: token,
        })
    }
}

fn extract_token(parts: &Parts) -> Option<String> {
    if let Some(value) = parts.headers.get(AUTHORIZATION) {
        if let Ok(raw) = value.to_str() {
            if let Some(token) = raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer "))
            {
                let trimmed = token.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
        }
    }
    // Suporte a ?token=... para clientes EventSource/SSE que não enviam header Authorization.
    let query = parts.uri.query()?;
    for pair in query.split('&') {
        if let Some(token) = pair.strip_prefix("token=") {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}
