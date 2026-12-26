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
    send_with_retry(state, reqwest::Method::GET, path, query, None, UPSTREAM_TIMEOUT).await
}

/// 列表类接口的一次取样结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sample {
    /// 已经够用，可以停。
    Ready,
    /// 表还是空的：目录第一次访问时上游 location 服务通常还没启动完。
    Empty,
    /// 表非空，但缺会话当前在用的那一项：可能仍在分批加载，也可能确实没有。
    Missing,
}

/// 取一份列表，必要时重新取样。
///
/// 上游按目录懒加载 location 服务。某个目录久未访问、或服务刚重启时，第一次请求会
/// 碰上服务启动窗口：`/api/model`、`/api/agent` 先返回空表，随后按 provider 分批补齐。
/// 空表按 100 毫秒重取；缺当前项时按 250 毫秒重取，连续两次内容一致就当作最终结果
/// （模型已下架这类情况只多取一次）。错误照旧直接返回，不重试。
pub async fn get_json_settled<F>(
    state: &AppState,
    path: &str,
    query: &[(&str, &str)],
    classify: F,
) -> Result<Value, UpstreamError>
where
    F: Fn(&Value) -> Sample,
{
    const EMPTY_WAIT: Duration = Duration::from_millis(100);
    const MISSING_WAIT: Duration = Duration::from_millis(250);
    const MAX_WAIT: Duration = Duration::from_millis(1500);
    let start = tokio::time::Instant::now();
    let mut value = get_json(state, path, query).await?;
    loop {
        match classify(&value) {
            Sample::Ready => return Ok(value),
            Sample::Empty => {
                if start.elapsed() >= MAX_WAIT {
                    return Ok(value);
                }
                tokio::time::sleep(EMPTY_WAIT).await;
                value = get_json(state, path, query).await?;
            }
            Sample::Missing => {
                if start.elapsed() >= MAX_WAIT {
                    return Ok(value);
                }
                tokio::time::sleep(MISSING_WAIT).await;
                let next = get_json(state, path, query).await?;
                let stable = next == value;
                value = next;
                if stable {
                    return Ok(value);
                }
            }
        }
    }
}

/// 取一份没有「当前项」可等的列表，连续两次内容一致且非空就停，超时退回最后一次。
///
/// 供新建会话页使用：它不指定目录，但上游刚重启时 `/api/model`、`/api/agent`
/// 同样可能先返回空表或半张表，单次取样会留下缺 provider 的下拉框。
pub async fn get_json_stable(
    state: &AppState,
    path: &str,
    query: &[(&str, &str)],
) -> Result<Value, UpstreamError> {
    get_json_settled(state, path, query, |value| {
        let non_empty = value
            .get("data")
            .and_then(|v| v.as_array())
            .is_some_and(|list| !list.is_empty());
        if non_empty {
            Sample::Missing
        } else {
            Sample::Empty
        }
    })
    .await
}

/// 写操作：POST / PATCH / DELETE。401 时与 GET 一样重读密码重试一次。
pub async fn send_json(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, UpstreamError> {
    send_with_retry(state, method, path, &[], body.as_ref(), UPSTREAM_TIMEOUT).await
}

/// 与 `send_json` 相同，但使用调用方指定的上游超时。
/// 分叉要复制整段会话历史，大会话耗时可能远超默认的 10 秒。
pub async fn send_json_with_timeout(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
    timeout: Duration,
) -> Result<Value, UpstreamError> {
    send_with_retry(state, method, path, &[], body.as_ref(), timeout).await
}

async fn send_with_retry(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    query: &[(&str, &str)],
    body: Option<&Value>,
    timeout: Duration,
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
        timeout,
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
                timeout,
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
