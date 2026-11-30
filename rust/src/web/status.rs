//! 顶栏右上角的连接状态。
//!
//! 只读 discovery 的 30 秒缓存，不额外请求上游：能渲染出列表/会话数据，
//! 就说明上游是可用的。连不上时给出 discovery 记录的原因。

use crate::config;
use crate::AppState;

pub struct Connection {
    pub text: String,
    pub class: &'static str,
    pub title: String,
}

pub async fn connection(state: &AppState) -> Connection {
    let snapshot = state.discovery.ensure(false).await;
    match &snapshot.base {
        Some(base) => Connection {
            text: format!("已连接 {base}"),
            class: "ok",
            title: format!(
                "服务地址: {base}；配置目录: {}",
                config::config_dir().display()
            ),
        },
        None => Connection {
            text: "未连接服务".to_string(),
            class: "bad",
            title: snapshot
                .error
                .clone()
                .unwrap_or_else(|| "未发现服务或缺失密码".to_string()),
        },
    }
}
