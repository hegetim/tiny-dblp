/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use crate::wire::{ErrorBody, ErrorCode, ErrorResponse};
use axum::{
    Json,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};

#[derive(Debug)]
pub enum Error {
    Api(
        StatusCode,
        ErrorCode,
        &'static str,
        Option<serde_json::Value>,
    ),
    Database(rusqlite::Error),
    Limit,
}
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}
impl Error {
    pub fn invalid(message: &'static str, parameter: &str) -> Self {
        Self::Api(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidRequest,
            message,
            Some(serde_json::json!({"parameter": parameter})),
        )
    }
    pub fn unavailable() -> Self {
        Self::Api(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Unavailable,
            "Service unavailable.",
            None,
        )
    }
    pub fn internal() -> Self {
        Self::Api(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::InternalError,
            "Internal server error.",
            None,
        )
    }
    pub fn fatal(&self) -> bool {
        matches!(self, Self::Database(rusqlite::Error::SqliteFailure(e, _)) if matches!(e.code,
            rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase |
            rusqlite::ErrorCode::SystemIoFailure | rusqlite::ErrorCode::CannotOpen))
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code, message, details) = match self {
            Self::Api(status, code, message, details) => (status, code, message, details),
            Self::Limit => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Unavailable,
                "Request exceeds service processing limits.",
                None,
            ),
            Self::Database(error) => {
                // Bound parameters are not logged. Keep database internals private.
                eprintln!("database request failed: {error}");
                let unavailable = matches!(
                    error.sqlite_error_code(),
                    Some(
                        rusqlite::ErrorCode::OperationInterrupted
                            | rusqlite::ErrorCode::TooBig
                            | rusqlite::ErrorCode::DatabaseBusy
                            | rusqlite::ErrorCode::DatabaseLocked
                            | rusqlite::ErrorCode::OutOfMemory
                            | rusqlite::ErrorCode::DatabaseCorrupt
                            | rusqlite::ErrorCode::NotADatabase
                            | rusqlite::ErrorCode::SystemIoFailure
                            | rusqlite::ErrorCode::CannotOpen
                    )
                );
                if unavailable {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        ErrorCode::Unavailable,
                        "Service unavailable.",
                        None,
                    )
                } else {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        ErrorCode::InternalError,
                        "Internal server error.",
                        None,
                    )
                }
            }
        };
        let mut response = (
            status,
            Json(ErrorResponse {
                error: ErrorBody {
                    code,
                    message: message.into(),
                    details,
                },
            }),
        )
            .into_response();
        if status == StatusCode::TOO_MANY_REQUESTS {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
        }
        if status == StatusCode::METHOD_NOT_ALLOWED {
            response
                .headers_mut()
                .insert(header::ALLOW, header::HeaderValue::from_static("GET, HEAD"));
        }
        response
    }
}
