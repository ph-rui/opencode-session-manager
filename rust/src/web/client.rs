//! 上游 JSON 客户端：服务端渲染直接调用 OpenCode API，不经过浏览器。

use std::fmt;
use std::time::Duration;

use axum::http::header::AUTHORIZATION;
use axum::http::HeaderValue;
use serde_json::Value;

use crate::discover;
use crate::AppState;

use super::page::query_url;

const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamError {
    /// 连不上、超时或响应不是 JSON。
    Unavailable(String),
    /// 上游返回非 2xx，附状态码与截断后的响应正文。
    Status(u16, String),
}

impl fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpstreamError::Unavailable(msg) => write!(f, "{msg}"),
            UpstreamError::Status(code, body) => {
                if body.is_empty() {
                    write!(f, "上游返回 {code}")
                } else {
                    write!(f, "上游返回 {code}: {body}")
                }
            }
        }
    }
}

/// 按给定地址与密码请求上游 JSON。
#[cfg(test)]
pub async fn fetch_json(
    client: &reqwest::Client,
    base: &str,
    password: &str,
    path: &str,
    query: &[(&str, &str)],
    timeout: Duration,
) -> Result<Value, UpstreamError> {
    fetch_request(
        client,
        base,
        password,
        &reqwest::Method::GET,
        path,
        query,
        None,
        timeout,
    )
    .await
}

/// 带方法、可选 JSON 请求体的上游调用。204 与空响应统一返回 `Value::Null`。
pub async fn fetch_request(
    client: &reqwest::Client,
    base: &str,
    password: &str,
    method: &reqwest::Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<&Value>,
    timeout: Duration,
) -> Result<Value, UpstreamError> {
    let url = format!("{base}{}", query_url(path, query));
    let auth = discover::auth_header(&Some(password.to_string()));
    let mut request = client.request(method.clone(), &url).timeout(timeout);
    if let Ok(value) = HeaderValue::from_str(&auth) {
        request = request.header(AUTHORIZATION, value);
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = match request.send().await {
        Ok(r) => r,
        Err(e) => return Err(UpstreamError::Unavailable(format!("连接上游失败: {e}"))),
    };
    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let trimmed: String = text.chars().take(500).collect();
        return Err(UpstreamError::Status(status.as_u16(), trimmed));
    }
    if status == reqwest::StatusCode::NO_CONTENT {
        return Ok(Value::Null);
    }
    let text = match response.text().await {
        Ok(text) => text,
        Err(e) => return Err(UpstreamError::Unavailable(format!("读取响应失败: {e}"))),
    };
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str::<Value>(&text)
        .map_err(|e| UpstreamError::Unavailable(format!("解析响应失败: {e}")))
}

async fn target(state: &AppState, refresh: bool) -> Result<(String, String), UpstreamError> {
    let snapshot = state.discovery.ensure(refresh).await;
    match (&snapshot.base, &snapshot.password) {
        (Some(base), Some(password)) => Ok((base.clone(), password.clone())),
        _ => Err(UpstreamError::Unavailable(
            snapshot
                .error
                .clone()
                .unwrap_or_else(|| "未发现 OpenCode 服务或缺失密码".to_string()),
        )),
    }
}

/// 用服务发现得到的地址与密码取 JSON；401 时强制重读密码并重试一次。
pub async fn get_json(
    state: &AppState,
    path: &str,
    query: &[(&str, &str)],
) -> Result<Value, UpstreamError> {
    send_with_retry(state, reqwest::Method::GET, path, query, None).await
}

/// 写操作：POST / PATCH / DELETE。401 时与 GET 一样重读密码重试一次。
pub async fn send_json(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, UpstreamError> {
    send_with_retry(state, method, path, &[], body.as_ref()).await
}

async fn send_with_retry(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<Value, UpstreamError> {
    let (base, password) = target(state, false).await?;
    let query_owned: Vec<(&str, &str)> = query.to_vec();
    match fetch_request(
        &state.client,
        &base,
        &password,
        &method,
        path,
        &query_owned,
        body,
        UPSTREAM_TIMEOUT,
    )
    .await
    {
        Err(UpstreamError::Status(401, _)) => {
            let (base, password) = target(state, true).await.map_err(|_| {
                UpstreamError::Unavailable("上游鉴权失败，重新发现服务后仍不可用".to_string())
            })?;
            fetch_request(
                &state.client,
                &base,
                &password,
                &method,
                path,
                &query_owned,
                body,
                UPSTREAM_TIMEOUT,
            )
            .await
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::Router;

    async fn spawn(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[tokio::test]
    async fn returns_json_on_200() {
        let base = spawn(Router::new().route(
            "/api/x",
            get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    r#"{"ok":true}"#,
                )
            }),
        ))
        .await;
        let value = fetch_json(
            &client(),
            &base,
            "pw",
            "/api/x",
            &[],
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        assert_eq!(value, serde_json::json!({"ok": true}));
    }

    #[tokio::test]
    async fn maps_status_and_body() {
        let base = spawn(
            Router::new()
                .route("/api/x", get(|| async { (StatusCode::NOT_FOUND, "nope") })),
        )
        .await;
        let err = fetch_json(
            &client(),
            &base,
            "pw",
            "/api/x",
            &[],
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert_eq!(err, UpstreamError::Status(404, "nope".to_string()));
        assert!(err.to_string().contains("404"));
    }

    #[tokio::test]
    async fn maps_timeout_to_unavailable() {
        let base = spawn(Router::new().route(
            "/api/x",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                "late"
            }),
        ))
        .await;
        let err = fetch_json(
            &client(),
            &base,
            "pw",
            "/api/x",
            &[],
            Duration::from_millis(50),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, UpstreamError::Unavailable(_)), "{err:?}");
    }

    #[tokio::test]
    async fn maps_unreachable_to_unavailable() {
        let err = fetch_json(
            &client(),
            "http://127.0.0.1:1",
            "pw",
            "/api/x",
            &[],
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, UpstreamError::Unavailable(_)), "{err:?}");
    }
}
