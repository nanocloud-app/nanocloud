//! Liveness endpoint, used by Docker `HEALTHCHECK` and monitoring tools.

/// `GET /healthz` — returns `200 ok` while the process is serving requests.
pub async fn healthz() -> &'static str {
    "ok"
}
