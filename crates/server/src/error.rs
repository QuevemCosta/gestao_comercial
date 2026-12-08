use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use gestao_comercial_core::application::error::AppError;
use gestao_comercial_protocol::ApiErrorBody;

/// Erro HTTP padronizado da API.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: "unauthorized",
            message: msg.into(),
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "forbidden",
            message: msg.into(),
        }
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: "bad_request",
            message: msg.into(),
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code: "conflict",
            message: msg.into(),
        }
    }

    pub fn too_many_requests(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "too_many_requests",
            message: msg.into(),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        let detail = msg.into();
        tracing::error!(error = %detail, "erro interno na API");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            message: "erro interno no servidor".to_owned(),
        }
    }
}

impl From<AppError> for ApiError {
    fn from(err: AppError) -> Self {
        match err {
            AppError::Validation(rule) => Self {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "domain_rule",
                message: rule.to_string(),
            },
            AppError::NotFound(entity) => Self {
                status: StatusCode::NOT_FOUND,
                code: "not_found",
                message: format!("{entity} não encontrado"),
            },
            AppError::Conflict(msg) => Self {
                status: StatusCode::CONFLICT,
                code: "conflict",
                message: msg,
            },
            AppError::Storage(msg) => {
                tracing::error!(error = %msg, "erro de armazenamento na API");
                Self {
                    status: StatusCode::INTERNAL_SERVER_ERROR,
                    code: "storage_error",
                    message: "erro interno de armazenamento".to_owned(),
                }
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ApiErrorBody {
            code: self.code.to_owned(),
            message: self.message,
        };
        (self.status, Json(body)).into_response()
    }
}
