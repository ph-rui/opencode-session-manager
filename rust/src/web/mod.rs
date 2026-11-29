//! 服务端渲染前端（阶段 1：骨架）。
//!
//! 页面由 `ocs` 直接渲染 HTML，不加载任何 JavaScript；现有 `/api/*` 代理与 `/__`
//! 端点保持不变。浏览器请求从这里进入，代理层不再承担界面逻辑。

pub mod client;
pub mod csrf;
pub mod forms;
pub mod page;
