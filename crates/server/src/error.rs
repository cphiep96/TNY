use axum::{Json, http::StatusCode, response::{IntoResponse, Response}};
use tny_shared::ApiError;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Lỗi trả cho người dùng. Thông điệp luôn là tiếng Việt và nói rõ cách xử lý.
#[derive(Debug)]
pub enum Error {
    Bad(String),
    Unauthorized,
    Forbidden(String),
    NotFound(&'static str),
    TooMany(String),
    Internal(anyhow::Error),
}

impl Error {
    pub fn message(&self) -> String {
        match self {
            Error::Bad(m) | Error::Forbidden(m) | Error::TooMany(m) => m.clone(),
            Error::Unauthorized => "Bạn cần đăng nhập để tiếp tục.".into(),
            Error::NotFound(what) => format!("Không tìm thấy {what}, hoặc bạn không có quyền xem."),
            Error::Internal(_) => "Máy chủ gặp lỗi. Hãy thử lại sau ít phút.".into(),
        }
    }
}

pub fn bad<T>(m: impl Into<String>) -> Result<T> {
    Err(Error::Bad(m.into()))
}

impl<E: Into<anyhow::Error>> From<E> for Error {
    fn from(e: E) -> Self {
        Error::Internal(e.into())
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match &self {
            Error::Bad(_) => StatusCode::BAD_REQUEST,
            Error::Unauthorized => StatusCode::UNAUTHORIZED,
            Error::Forbidden(_) => StatusCode::FORBIDDEN,
            Error::NotFound(_) => StatusCode::NOT_FOUND,
            Error::TooMany(_) => StatusCode::TOO_MANY_REQUESTS,
            Error::Internal(e) => {
                tracing::error!("lỗi nội bộ: {e:#}");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        (status, Json(ApiError { error: self.message() })).into_response()
    }
}
