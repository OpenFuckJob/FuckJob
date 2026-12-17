//! RPA 流程强类型异常分类。
//!
//! 过去编排层只能对 `anyhow::Error` 做字符串子串匹配，容易出现文案交叉误路由
//! （例如安全验证提示里写着“请完成验证或重新登录”，因含“重新登录”被误判为
//! 登录态失效而非风控验证拦截）。
//!
//! 引入 [`RpaFlowError`] 后，关键站点处理器直接返回强类型错误；编排层优先通过
//! [`downcast_rpa_flow_error`] 精准路由，同时保留对历史未包装字符串错误的兼容兜底。

use std::{borrow::Cow, fmt};

use crate::rpa::run_flow::PLATFORM_DAILY_CAP_PREFIX;

/// RPA 执行链路中需要编排层差异化处置的强类型错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpaFlowError {
    /// 平台登录态已失效，应暂停任务等待人工重新登录后恢复。
    AuthExpired(String),
    /// 触发安全验证 / 滑块 / 验证码 / 强风控拦截，应立即告警中止并保留页面。
    RiskVerification(String),
    /// 软风控限流（如 BOSS `code=37`），应写入冷却期并静默休眠（零请求）。
    SoftRiskCooldown(String),
    /// 平台侧每日沟通/投递上限已满，应冻结当日投递直至次日首窗口。
    PlatformDailyCap(String),
    /// 浏览器 / CDP 连接已断开，可在受控预算下尝试重连恢复。
    BrowserDisconnected(String),
}

impl RpaFlowError {
    pub fn auth_expired(message: impl Into<String>) -> anyhow::Error {
        anyhow::Error::new(Self::AuthExpired(message.into()))
    }

    pub fn risk_verification(message: impl Into<String>) -> anyhow::Error {
        anyhow::Error::new(Self::RiskVerification(message.into()))
    }

    pub fn soft_risk_cooldown(message: impl Into<String>) -> anyhow::Error {
        anyhow::Error::new(Self::SoftRiskCooldown(message.into()))
    }

    pub fn platform_daily_cap(message: impl Into<String>) -> anyhow::Error {
        let raw = message.into();
        let formatted = if raw.contains(PLATFORM_DAILY_CAP_PREFIX) {
            raw
        } else {
            format!("{PLATFORM_DAILY_CAP_PREFIX} {raw}")
        };
        anyhow::Error::new(Self::PlatformDailyCap(formatted))
    }

    pub fn browser_disconnected(message: impl Into<String>) -> anyhow::Error {
        anyhow::Error::new(Self::BrowserDisconnected(message.into()))
    }

    pub fn message(&self) -> &str {
        match self {
            Self::AuthExpired(msg)
            | Self::RiskVerification(msg)
            | Self::SoftRiskCooldown(msg)
            | Self::PlatformDailyCap(msg)
            | Self::BrowserDisconnected(msg) => msg,
        }
    }
}

impl fmt::Display for RpaFlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for RpaFlowError {}

/// 从 `anyhow::Error` 中提取强类型 [`RpaFlowError`]（支持外层 `.context(...)` 包装或链内包装）。
pub fn downcast_rpa_flow_error(error: &anyhow::Error) -> Option<&RpaFlowError> {
    error
        .downcast_ref::<RpaFlowError>()
        .or_else(|| error.chain().find_map(|cause| cause.downcast_ref::<RpaFlowError>()))
}

/// 统一错误分类入口的输入适配器：
/// - 传入 `&anyhow::Error` 或 `&RpaFlowError` 时优先走强类型精确路由；
/// - 传入 `&str` / `&String` 时无缝兼容既有字符串兜底路由。
pub trait FlowErrorInput {
    fn rpa_flow_error(&self) -> Option<&RpaFlowError>;
    fn error_message(&self) -> Cow<'_, str>;
}

impl FlowErrorInput for anyhow::Error {
    fn rpa_flow_error(&self) -> Option<&RpaFlowError> {
        downcast_rpa_flow_error(self)
    }

    fn error_message(&self) -> Cow<'_, str> {
        Cow::Owned(format!("{self:#}"))
    }
}

impl FlowErrorInput for RpaFlowError {
    fn rpa_flow_error(&self) -> Option<&RpaFlowError> {
        Some(self)
    }

    fn error_message(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.message())
    }
}

impl FlowErrorInput for str {
    fn rpa_flow_error(&self) -> Option<&RpaFlowError> {
        None
    }

    fn error_message(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }
}

impl FlowErrorInput for String {
    fn rpa_flow_error(&self) -> Option<&RpaFlowError> {
        None
    }

    fn error_message(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

impl FlowErrorInput for &str {
    fn rpa_flow_error(&self) -> Option<&RpaFlowError> {
        None
    }

    fn error_message(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downcast_finds_direct_and_context_wrapped_flow_errors() {
        let direct = RpaFlowError::risk_verification("猎聘安全验证弹窗拦截，请完成验证或重新登录");
        assert!(matches!(
            downcast_rpa_flow_error(&direct),
            Some(RpaFlowError::RiskVerification(_))
        ));

        let with_outer_ctx = direct.context("处理会话失败");
        assert!(matches!(
            downcast_rpa_flow_error(&with_outer_ctx),
            Some(RpaFlowError::RiskVerification(_))
        ));

        let wrapped_via_context = anyhow::anyhow!("underlying cdp timeout")
            .context(RpaFlowError::AuthExpired("登录态已失效".to_string()));
        assert!(matches!(
            downcast_rpa_flow_error(&wrapped_via_context),
            Some(RpaFlowError::AuthExpired(_))
        ));

        let plain = anyhow::anyhow!("普通网络超时");
        assert!(downcast_rpa_flow_error(&plain).is_none());
    }

    #[test]
    fn platform_daily_cap_constructor_preserves_or_prepends_prefix() {
        let without_prefix = RpaFlowError::platform_daily_cap("BOSS 今日沟通已达上限");
        assert!(without_prefix.to_string().starts_with(PLATFORM_DAILY_CAP_PREFIX));

        let with_prefix = RpaFlowError::platform_daily_cap(format!(
            "{PLATFORM_DAILY_CAP_PREFIX} 猎聘今日沟通已达上限"
        ));
        assert_eq!(
            with_prefix
                .to_string()
                .matches(PLATFORM_DAILY_CAP_PREFIX)
                .count(),
            1
        );
    }
}
