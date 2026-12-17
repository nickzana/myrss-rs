pub mod auth;
pub mod fever;
pub mod greader;
pub mod native;

use axum::{
    http::{header, HeaderValue},
    response::{Html, IntoResponse},
    Router,
};
use std::sync::Arc;
use tower_http::{limit::RequestBodyLimitLayer, set_header::SetResponseHeaderLayer};

pub fn router(state: Arc<crate::AppState>) -> Router {
    let images = if state.config.server.allow_remote_media() {
        "https:"
    } else {
        ""
    };
    let csp = format!("default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: {images}; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'");
    Router::new()
        .route("/", axum::routing::get(index))
        .route("/app.js", axum::routing::get(js))
        .route("/style.css", axum::routing::get(css))
        .route("/health", axum::routing::get(|| async { "ok" }))
        .route("/ready", axum::routing::get(ready))
        .nest("/api/v1", native::router())
        .merge(auth::router())
        .nest("/api/greader.php", greader::router())
        .route(
            "/api/fever.php",
            axum::routing::post(fever::handle).get(fever::handle),
        )
        .layer(tower_http::trace::TraceLayer::new_for_http().on_response(
            |res: &axum::http::Response<_>, latency: std::time::Duration, _span: &tracing::Span| {
                tracing::debug!(status = %res.status().as_u16(), ?latency, "request");
            },
        ))
        .layer(RequestBodyLimitLayer::new(16 * 1024 * 1024))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_str(&csp).expect("static CSP"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .with_state(state)
}
async fn index() -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))],
        Html(
            include_str!("../../static/index.html")
                .replace("APP_VERSION", env!("CARGO_PKG_VERSION")),
        ),
    )
}
async fn js() -> ([(header::HeaderName, HeaderValue); 2], &'static str) {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/javascript"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        include_str!("../../static/app.js"),
    )
}
async fn css() -> ([(header::HeaderName, HeaderValue); 2], &'static str) {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("text/css")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        include_str!("../../static/style.css"),
    )
}
async fn ready(
    axum::extract::State(state): axum::extract::State<Arc<crate::AppState>>,
) -> impl IntoResponse {
    match sqlx::query("SELECT 1").execute(&state.pool).await {
        Ok(_) => axum::http::StatusCode::OK,
        Err(_) => axum::http::StatusCode::SERVICE_UNAVAILABLE,
    }
}
