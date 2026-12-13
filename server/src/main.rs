//! Flux Media Server.
//!
//! For now the server only serves the web UI and a health check. Libraries,
//! streaming and the rest of the API are added on top of this.

use std::{env, net::SocketAddr, path::PathBuf};

use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("FLUX_LOG")
                .unwrap_or_else(|_| "info,tower_http=warn".into()),
        )
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let web_dir = PathBuf::from(env::var("FLUX_WEB_DIR").unwrap_or_else(|_| "/app/web".into()));
    let port: u16 = env::var("FLUX_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8484);

    let app = app(web_dir.clone());
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("could not listen on {addr}: {e}"));

    tracing::info!("Flux {VERSION} listening on http://{addr} (web UI from {})", web_dir.display());
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await
        .expect("server error");
}

fn app(web_dir: PathBuf) -> Router {
    let not_found = ServeFile::new(web_dir.join("index.html"));
    Router::new()
        .route("/api/health", get(health))
        .fallback_service(ServeDir::new(&web_dir).fallback(not_found))
        .layer(TraceLayer::new_for_http())
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "name": "Flux Media Server", "version": VERSION }))
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("Flux is shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    fn web() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../web")
    }

    #[tokio::test]
    async fn health_reports_ok() {
        let res = app(web())
            .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let body = axum::body::to_bytes(res.into_body(), 1 << 16).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["status"], "ok");
    }

    #[tokio::test]
    async fn root_serves_the_web_ui() {
        let res = app(web())
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let body = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("flux-ui.js"));
    }
}
