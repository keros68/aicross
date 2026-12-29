//! TASK-106（M1）：错误四分流、轻量通道健康冷却、单次任务硬上限与零依赖 SHA-256。
//!
//! 持久化文件：`<AICROSS_HOME>/channel-health.json`（由 `channel-health.lock` 串行读写）。
//! 只记录通道状态、错误分类、失败次数与冷却截止时间，绝不写入任何凭据或任务正文。

use crate::channels::{self, QuotaHit};
use crate::file_lock::FileLock;
use chrono::{DateTime, Duration as ChronoDuration, Local, SecondsFormat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HEALTH_LOCK_TIMEOUT: Duration = Duration::from_secs(10);
const TRANSIENT_429_COOLDOWNS_SECS: [i64; 3] = [90, 180, 300];
const INFRA_COOLDOWNS_SECS: [i64; 3] = [300, 900, 3600];
const DEFAULT_QUOTA_COOLDOWN_SECS: i64 = 900;
const MODEL_BROKEN_COOLDOWN_SECS: i64 = 86_400;
const INFRA_FAILURE_THRESHOLD: u32 = 2;

/// 四类通道错误分流（外加普通非本地基础设施失败 `TransientInfra`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorClass {
    /// 无明确周期重置的瞬时并发 / 速率 429：只短冷却单模型，不连坐 `billing_source`，不开付费阀。
    TransientRateLimit,
    /// 明确的周期额度 / 余额耗尽（402 / 明确配额文案 / 带 `resets_at`）：有共享额度源时可联动。
    QuotaExhausted,
    /// 模型下线（404 / 410 / unknown model）或真身不符（`identity_mismatch`）：单模型长冷却 24h。
    ModelOrIdentityBroken,
    /// 本地执行错 / 用户取消 / 参数或工作区错：严禁计入通道失败计数与冷却。
    LocalOrRequestFatal,
    /// 普通非本地基础设施错误（5xx / 超时 / 断连）：连续 2 次触发短冷却并退避。
    TransientInfra,
}

impl ErrorClass {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::TransientRateLimit => "transient_rate_limit",
            Self::QuotaExhausted => "quota_exhausted",
            Self::ModelOrIdentityBroken => "model_or_identity_broken",
            Self::LocalOrRequestFatal => "local_or_request_fatal",
            Self::TransientInfra => "transient_infra",
        }
    }
}

/// 通道响应身份证据等级。
pub(crate) fn identity_evidence(
    agent: &str,
    provider: &str,
    status: &str,
    model_reported: &str,
) -> &'static str {
    if status == "identity_mismatch" {
        return "真身不符";
    }
    let norm_agent = channels::normalize_agent(agent);
    let is_native = matches!(norm_agent, "claude" | "codex" | "kimi" | "agy")
        && provider.trim().is_empty();
    if is_native {
        if !model_reported.trim().is_empty() {
            "官方直连（响应一致）"
        } else {
            "官方直连"
        }
    } else if !model_reported.trim().is_empty() {
        "响应一致"
    } else {
        "未报告"
    }
}

/// 归类单次外部调用失败，避免瞬时并发 429 与周期额度耗尽混为一谈，
/// 同时确保本地错误与用户取消绝不污染远程通道健康状态。
pub(crate) fn classify_failure(
    status: &str,
    raw_stderr: &str,
    error_msg: &str,
    exit_code: Option<i32>,
) -> (ErrorClass, Option<QuotaHit>) {
    match status {
        "cancelled" | "validation_failed" | "no_changes" | "unclear" | "skipped" => {
            return (ErrorClass::LocalOrRequestFatal, None);
        }
        "identity_mismatch" => {
            return (ErrorClass::ModelOrIdentityBroken, None);
        }
        "quota_exhausted" => {
            let combined = format!("{raw_stderr}\n{error_msg}");
            let hit = channels::classify_quota(&combined, exit_code, None);
            return classify_quota_hit(&combined, hit);
        }
        _ => {}
    }

    let trimmed_err = error_msg.trim();
    let combined = format!("{raw_stderr}\n{error_msg}");
    // 先判明确的模型/真身失效与额度耗尽，再判本地错误，避免远端 invalid_request_error(余额不足/model_not_found) 被误吞。
    if is_model_broken_error(&combined) {
        return (ErrorClass::ModelOrIdentityBroken, None);
    }

    if let Some(hit) = channels::classify_quota(&combined, exit_code, None) {
        return classify_quota_hit(&combined, Some(hit));
    }

    let lower_combined = combined.to_ascii_lowercase();
    if has_http_402(&combined)
        || [
            "credit balance is too low",
            "insufficient_quota",
            "insufficient balance",
            "exceeded your current quota",
        ]
        .iter()
        .any(|m| lower_combined.contains(m))
    {
        return (ErrorClass::QuotaExhausted, None);
    }

    if is_local_or_request_error(trimmed_err, raw_stderr) {
        return (ErrorClass::LocalOrRequestFatal, None);
    }

    (ErrorClass::TransientInfra, None)
}

fn has_http_402(text: &str) -> bool {
    use regex::Regex;
    use std::sync::OnceLock;
    static RE_HTTP_402: OnceLock<Regex> = OnceLock::new();
    RE_HTTP_402
        .get_or_init(|| {
            Regex::new(
                r#"(?i)(?:http(?:/[12](?:\.1)?)?|status(?:[\s_-]?code)?|error(?:\s+code)?)\s*["']?[:=\s]+["']?402\b|\b402\s+payment\b"#,
            )
            .unwrap()
        })
        .is_match(text)
}

fn classify_quota_hit(combined: &str, hit: Option<QuotaHit>) -> (ErrorClass, Option<QuotaHit>) {
    let lower = combined.to_ascii_lowercase();
    let has_http_402 = has_http_402(combined);

    let has_short_window_rate = [
        "concurrent",
        "concurrency",
        "requests per minute",
        "tokens per minute",
        "per minute",
        "rpm",
        "tpm",
        "burst",
        "并发",
        "频率",
    ]
    .iter()
    .any(|marker| lower.contains(marker) || combined.contains(marker));

    let has_concurrency_or_burst = has_short_window_rate || lower.contains("too many requests");

    let hard_quota_or_balance = hit.as_ref().is_some_and(|h| h.reason == "balance")
        || has_http_402
        || [
            "insufficient balance",
            "insufficient_quota",
            "exceeded your current quota",
            "credit balance is too low",
            "欠费",
            "余额不足",
        ]
        .iter()
        .any(|marker| lower.contains(marker) || combined.contains(marker))
        || (lower.contains("quota exceeded") && !has_short_window_rate);

    let has_cycle_or_balance = hard_quota_or_balance
        || hit.as_ref().is_some_and(|h| h.resets_at.is_some())
        || [
            "usage limit",
            "session limit",
            "monthly limit",
            "weekly limit",
            "daily limit",
            "credit",
            "billing",
            "额度",
            "限额",
            "配额",
            "余额",
            "上限",
        ]
        .iter()
        .any(|marker| lower.contains(marker) || combined.contains(marker));

    // 无明确周期重置时刻、且非硬余额/配额耗尽（或显式提及并发/瞬时限流）→ 归类为瞬时 429。
    if !has_cycle_or_balance
        || (has_concurrency_or_burst
            && hit.as_ref().and_then(|h| h.resets_at.as_ref()).is_none()
            && !hard_quota_or_balance)
    {
        return (ErrorClass::TransientRateLimit, hit);
    }

    (ErrorClass::QuotaExhausted, hit)
}

fn is_local_or_request_error(error_msg: &str, _raw_stderr: &str) -> bool {
    // 只匹配引擎/本地明确产生的错误文本（不拿宽松子串去扫整个远端 stderr）。
    let local_markers = [
        "派发已取消",
        "已取消",
        "创建工作目录失败",
        "创建盲审",
        "创建 worktree 失败",
        "未指定 agent/model",
        "缺少模型",
        "未实测通道",
        "写权限必须为只读",
        "超过总请求上限",
        "已达单次任务",
        "已达按次计费",
        "无可用异厂商备选",
        "只能只读",
        "盲审目录都在使用中",
        "项目目录不存在",
        "路径不安全",
        "参数无效",
        "context_length_exceeded",
        "未找到可执行文件",
        "可执行文件不存在",
        "冻结 worktree 候选快照失败",
        "写入派发意图失败",
    ];
    if local_markers.iter().any(|marker| error_msg.contains(marker))
        || (error_msg.starts_with("启动 ") && error_msg.contains("失败："))
    {
        return true;
    }
    let lower = error_msg.to_ascii_lowercase();
    (lower.contains("enoent") || (lower.contains("permission denied") && !lower.contains("api")))
        && !lower.contains("http")
}

fn is_model_broken_error(combined: &str) -> bool {
    let lower = combined.to_ascii_lowercase();
    [
        "model_not_found",
        "model not found",
        "unknown model",
        "no such model",
        "model does not exist",
        "model is deprecated",
        "accessdenied.unpurchased",
        "is not supported when using",
        "410 gone",
        "\"status\":404",
        "http 404",
        "http/1.1 404",
        "http/2 404",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// 规范化的模型健康键：`agent:provider:model`。
pub(crate) fn health_key(agent: &str, provider: &str, model: &str) -> String {
    format!(
        "{}:{}:{}",
        channels::normalize_agent(agent).trim(),
        provider.trim(),
        model.trim()
    )
}

/// 判断该计费源是否为已确认的多模型共享额度源（聚合订阅 / 第三方 coding plan）。
/// 只有确认共享时，周期额度耗尽才联动冷却同源其余模型；通用空串或单模型默认不盲目连坐。
pub(crate) fn is_shared_billing_source(billing_source: &str) -> bool {
    let trimmed = billing_source.trim();
    if trimmed.is_empty() {
        return false;
    }
    // 聚合平台 / 第三方 coding plan（如 qwen-token-plan-cn / zai-coding-cn / bigmodel）
    // 或明确标出的共享订阅源。
    !trimmed.eq_ignore_ascii_case("unknown") && trimmed != "未知" && trimmed != "按次"
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelHealthEntry {
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_error_class: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_error: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_failed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_until: Option<String>,
    #[serde(default)]
    pub cooldown_level: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub billing_source: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BillingCooldown {
    pub cooldown_until: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelHealthStore {
    pub version: u32,
    #[serde(default)]
    pub entries: BTreeMap<String, ChannelHealthEntry>,
    #[serde(default)]
    pub billing_cooldowns: BTreeMap<String, BillingCooldown>,
}

impl Default for ChannelHealthStore {
    fn default() -> Self {
        Self {
            version: 1,
            entries: BTreeMap::new(),
            billing_cooldowns: BTreeMap::new(),
        }
    }
}

pub(crate) fn health_file(root: &Path) -> PathBuf {
    root.join("channel-health.json")
}

fn health_lock_file(root: &Path) -> PathBuf {
    root.join("channel-health.lock")
}

enum HealthLoadError {
    Io(String),
    Corrupt,
}

fn load_health_store_strict(root: &Path) -> Result<ChannelHealthStore, HealthLoadError> {
    let path = health_file(root);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| HealthLoadError::Corrupt),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ChannelHealthStore::default()),
        Err(e) => Err(HealthLoadError::Io(format!("读取通道健康文件 {} 失败：{e}", path.display()))),
    }
}

pub(crate) fn load_health_store(root: &Path) -> ChannelHealthStore {
    load_health_store_strict(root).unwrap_or_default()
}

fn save_health_store_unlocked(root: &Path, store: &ChannelHealthStore) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| format!("创建健康状态目录失败：{e}"))?;
    let path = health_file(root);
    let tmp = root.join(format!(".channel-health.{}.tmp", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(store)
        .map_err(|e| format!("序列化通道健康状态失败：{e}"))?;
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|e| format!("创建临时健康文件失败：{e}"))?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("写入临时健康文件失败：{e}"))?;
        crate::paths::replace_file_with_retry(&tmp, &path)
            .map_err(|e| format!("替换通道健康文件失败：{e}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn update_health_store<T>(
    root: &Path,
    mutate: impl FnOnce(&mut ChannelHealthStore) -> T,
) -> Result<T, String> {
    let _lock = FileLock::acquire(&health_lock_file(root), HEALTH_LOCK_TIMEOUT)?;
    let mut store = match load_health_store_strict(root) {
        Ok(store) => store,
        Err(HealthLoadError::Io(msg)) => return Err(msg),
        Err(HealthLoadError::Corrupt) => {
            // 仅在 JSON 明确损坏时改名备份后自愈重建；瞬时 I/O 锁冲突直接报错，绝不误清空历史冷却。
            let path = health_file(root);
            if path.exists() {
                let short_id = &uuid::Uuid::new_v4().simple().to_string()[..8];
                let backup = root.join(format!(
                    "channel-health.json.corrupt.{}.{}",
                    Local::now().timestamp_millis(),
                    short_id
                ));
                fs::rename(&path, &backup)
                    .map_err(|e| format!("备份损坏的通道健康文件失败：{e}"))?;
            }
            ChannelHealthStore::default()
        }
    };
    let out = mutate(&mut store);
    save_health_store_unlocked(root, &store)?;
    Ok(out)
}

fn parse_rfc3339_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn format_future_rfc3339(now_ms: i64, add_secs: i64) -> String {
    let target_ms = now_ms.saturating_add(add_secs.saturating_mul(1000));
    DateTime::from_timestamp_millis(target_ms)
        .map(|utc| utc.with_timezone(&Local).to_rfc3339_opts(SecondsFormat::Secs, false))
        .unwrap_or_else(|| {
            (Local::now() + ChronoDuration::seconds(add_secs))
                .to_rfc3339_opts(SecondsFormat::Secs, false)
        })
}

fn now_rfc3339_at(now_ms: i64) -> String {
    DateTime::from_timestamp_millis(now_ms)
        .map(|utc| utc.with_timezone(&Local).to_rfc3339_opts(SecondsFormat::Secs, false))
        .unwrap_or_else(|| Local::now().to_rfc3339_opts(SecondsFormat::Secs, false))
}

/// 写入健康记录前用正则做全文脱敏并截断：覆盖 JSON 引号内凭据、Bearer token、URL 凭据与查询参数。
fn truncate_reason(text: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;
    static RE_URL_CRED: OnceLock<Regex> = OnceLock::new();
    static RE_URL_QUERY: OnceLock<Regex> = OnceLock::new();
    static RE_BEARER: OnceLock<Regex> = OnceLock::new();
    static RE_PREFIX_KEY: OnceLock<Regex> = OnceLock::new();
    static RE_KV_SECRET: OnceLock<Regex> = OnceLock::new();

    let clipped: String = text.trim().chars().take(400).collect();
    let s = RE_URL_CRED
        .get_or_init(|| Regex::new(r"(?i)([a-z][a-z0-9+.-]*://)[^/\s@]+@").unwrap())
        .replace_all(&clipped, "$1[REDACTED]@");
    let s = RE_URL_QUERY
        .get_or_init(|| Regex::new(r#"(?i)([a-z][a-z0-9+.-]*://[^\s"'<>?]+)\?[^\s"'<>]+"#).unwrap())
        .replace_all(&s, "$1");
    let s = RE_BEARER
        .get_or_init(|| Regex::new(r#"(?i)bearer\s+[^\s"',}\]\\]+"#).unwrap())
        .replace_all(&s, "Bearer [REDACTED]");
    let s = RE_PREFIX_KEY
        .get_or_init(|| Regex::new(r"\b(?:sk-[A-Za-z0-9_-]{6,}|AIza[A-Za-z0-9_-]{10,}|ghp_[A-Za-z0-9]{10,}|xox[baprs]-[A-Za-z0-9-]{8,})\b").unwrap())
        .replace_all(&s, "[REDACTED]");
    let s = RE_KV_SECRET
        .get_or_init(|| Regex::new(r#"(?i)(api[_-]?key|auth[_-]?token|access[_-]?token|token|secret|authorization)((?:\\?["'])?\s*[:=]\s*(?:\\?["'])?)[^\s"',}&\\]+"#).unwrap())
        .replace_all(&s, "$1$2[REDACTED]");

    let normalized = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= 120 {
        normalized
    } else {
        let mut out: String = normalized.chars().take(120).collect();
        out.push('…');
        out
    }
}

/// 保证新冷却截止时间单调不缩水：不会用 90 秒短冷却覆盖尚未过期的 24 小时冷却。
fn keep_longer_cooldown(existing: Option<&str>, proposed: &str, now_ms: i64) -> String {
    let existing_ms = existing
        .and_then(parse_rfc3339_ms)
        .filter(|ts| *ts > now_ms)
        .unwrap_or(0);
    let proposed_ms = parse_rfc3339_ms(proposed).unwrap_or(0);
    if existing_ms > proposed_ms {
        existing.unwrap_or(proposed).to_string()
    } else {
        proposed.to_string()
    }
}

/// 纯函数更新健康表（供单测与文件持久化共用）。
/// 返回开启/更新的冷却说明（无冷却时返回 `None`）。
pub(crate) fn apply_failure_to_store(
    store: &mut ChannelHealthStore,
    key: &str,
    billing_source: &str,
    class: ErrorClass,
    error_msg: &str,
    resets_at: Option<&str>,
    now_ms: i64,
) -> Option<String> {
    if class == ErrorClass::LocalOrRequestFatal {
        return None;
    }
    let now_str = now_rfc3339_at(now_ms);
    let entry = store.entries.entry(key.to_string()).or_default();
    let active_model_broken = entry.last_error_class == ErrorClass::ModelOrIdentityBroken.as_str()
        && entry
            .cooldown_until
            .as_deref()
            .and_then(parse_rfc3339_ms)
            .is_some_and(|ts| ts > now_ms);
    if !active_model_broken {
        entry.last_error_class = class.as_str().to_string();
    }
    entry.last_error = truncate_reason(error_msg);
    entry.last_failed_at = now_str.clone();
    if !billing_source.trim().is_empty() {
        entry.billing_source = billing_source.trim().to_string();
    }

    match class {
        ErrorClass::LocalOrRequestFatal => None,
        ErrorClass::TransientRateLimit => {
            // 瞬时并发 429：只短冷却当前模型，不连坐 billing_source，不缩水已有更长冷却。
            let idx = (entry.cooldown_level as usize).min(TRANSIENT_429_COOLDOWNS_SECS.len() - 1);
            let secs = TRANSIENT_429_COOLDOWNS_SECS[idx];
            entry.cooldown_level = entry.cooldown_level.saturating_add(1).min(10);
            let proposed = format_future_rfc3339(now_ms, secs);
            let until = keep_longer_cooldown(entry.cooldown_until.as_deref(), &proposed, now_ms);
            entry.cooldown_until = Some(until.clone());
            Some(format!("瞬时限流，单模型短冷却至 {until}"))
        }
        ErrorClass::QuotaExhausted => {
            let proposed = resets_at
                .filter(|v| parse_rfc3339_ms(v).is_some_and(|ts| ts > now_ms))
                .map(str::to_string)
                .unwrap_or_else(|| format_future_rfc3339(now_ms, DEFAULT_QUOTA_COOLDOWN_SECS));
            let until = keep_longer_cooldown(entry.cooldown_until.as_deref(), &proposed, now_ms);
            entry.cooldown_until = Some(until.clone());
            entry.cooldown_level = entry.cooldown_level.saturating_add(1).min(10);
            if is_shared_billing_source(billing_source) {
                // 共享计费源只按本次额度事件的 proposed 更新，绝不把单模型 24h 故障锁外溢到共享源。
                let existing_bc = store
                    .billing_cooldowns
                    .get(billing_source.trim())
                    .map(|b| b.cooldown_until.as_str());
                let bc_until = keep_longer_cooldown(existing_bc, &proposed, now_ms);
                store.billing_cooldowns.insert(
                    billing_source.trim().to_string(),
                    BillingCooldown {
                        cooldown_until: bc_until,
                        reason: truncate_reason(error_msg),
                        updated_at: now_str,
                    },
                );
            }
            Some(format!("额度耗尽，冷却至 {until}"))
        }
        ErrorClass::ModelOrIdentityBroken => {
            let proposed = format_future_rfc3339(now_ms, MODEL_BROKEN_COOLDOWN_SECS);
            let until = keep_longer_cooldown(entry.cooldown_until.as_deref(), &proposed, now_ms);
            entry.cooldown_until = Some(until.clone());
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            Some(format!("模型不可用或真身不符，冷却 24 小时至 {until}"))
        }
        ErrorClass::TransientInfra => {
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            if entry.consecutive_failures >= INFRA_FAILURE_THRESHOLD {
                let idx = (entry.cooldown_level as usize).min(INFRA_COOLDOWNS_SECS.len() - 1);
                let secs = INFRA_COOLDOWNS_SECS[idx];
                entry.cooldown_level = entry.cooldown_level.saturating_add(1).min(10);
                let proposed = format_future_rfc3339(now_ms, secs);
                let until = keep_longer_cooldown(entry.cooldown_until.as_deref(), &proposed, now_ms);
                entry.cooldown_until = Some(until.clone());
                Some(format!(
                    "连续失败 {} 次，冷却至 {until}",
                    entry.consecutive_failures
                ))
            } else {
                None
            }
        }
    }
}

pub(crate) fn apply_success_to_store(store: &mut ChannelHealthStore, key: &str) {
    let now_ms = Local::now().timestamp_millis();
    if let Some(entry) = store.entries.get_mut(key) {
        // 未过期的模型/真身失效 24h 锁不由并发迟到成功自动抹除，需手动 clear 或等过期。
        if entry.last_error_class == ErrorClass::ModelOrIdentityBroken.as_str()
            && entry
                .cooldown_until
                .as_deref()
                .and_then(parse_rfc3339_ms)
                .is_some_and(|ts| ts > now_ms)
        {
            return;
        }
        entry.consecutive_failures = 0;
        entry.cooldown_level = 0;
        entry.cooldown_until = None;
        entry.last_error_class.clear();
        entry.last_error.clear();
    }
}

/// 查询某模型（或已确认共享额度源）当前是否处于生效中的冷却期。
pub(crate) fn active_cooldown_reason(
    store: &ChannelHealthStore,
    key: &str,
    billing_source: &str,
    now_ms: i64,
) -> Option<String> {
    if let Some(entry) = store.entries.get(key) {
        if let Some(until) = entry.cooldown_until.as_deref() {
            if parse_rfc3339_ms(until).is_some_and(|ts| ts > now_ms) {
                let label = match entry.last_error_class.as_str() {
                    "transient_rate_limit" => "瞬时限流冷却中",
                    "quota_exhausted" => "额度冷却中",
                    "model_or_identity_broken" => "模型异常冷却中",
                    _ => "连续失败冷却中",
                };
                return Some(format!("{label}（至 {until}）"));
            }
        }
    }
    if is_shared_billing_source(billing_source) {
        if let Some(bc) = store.billing_cooldowns.get(billing_source.trim()) {
            if parse_rfc3339_ms(&bc.cooldown_until).is_some_and(|ts| ts > now_ms) {
                return Some(format!(
                    "共享额度源 {} 冷却中（至 {}）",
                    billing_source.trim(),
                    bc.cooldown_until
                ));
            }
        }
    }
    None
}

pub(crate) fn record_failure_at(
    root: &Path,
    key: &str,
    billing_source: &str,
    class: ErrorClass,
    error_msg: &str,
    resets_at: Option<&str>,
) -> Option<String> {
    if class == ErrorClass::LocalOrRequestFatal {
        return None;
    }
    let now_ms = Local::now().timestamp_millis();
    update_health_store(root, |store| {
        apply_failure_to_store(store, key, billing_source, class, error_msg, resets_at, now_ms)
    })
    .ok()
    .flatten()
}

#[cfg_attr(test, allow(dead_code))]
pub(crate) fn record_success_at(root: &Path, key: &str) {
    let _ = update_health_store(root, |store| apply_success_to_store(store, key));
}

pub(crate) fn clear_health_at(root: &Path, key_filter: Option<&str>) -> Result<usize, String> {
    update_health_store(root, |store| match key_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(target) => {
            let mut removed = 0;
            if store.entries.remove(target).is_some() {
                removed += 1;
            }
            if store.billing_cooldowns.remove(target).is_some() {
                removed += 1;
            }
            removed
        }
        None => {
            let total = store.entries.len() + store.billing_cooldowns.len();
            store.entries.clear();
            store.billing_cooldowns.clear();
            total
        }
    })
}

/// 同阶段盲审并发原子厂商预留表：
/// 初始化写入被审作者/宿主厂商及本阶段全部盲审主选厂商；
/// 任一盲审节点降级前必须原子预留新厂商，杜绝两路并行盲审同时降级落到同一厂商。
#[derive(Debug, Default)]
pub(crate) struct StageVendorRegistry {
    occupied: Mutex<HashSet<String>>,
}

impl StageVendorRegistry {
    pub(crate) fn new<I, S>(initial_vendors: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut set = HashSet::new();
        for v in initial_vendors {
            if let Some(norm) = normalize_known_vendor(v.as_ref()) {
                set.insert(norm);
            }
        }
        Self {
            occupied: Mutex::new(set),
        }
    }

    /// 原子检查并占用厂商；厂商未知或已被占用时返回 `false`。
    pub(crate) fn try_reserve(&self, vendor: &str) -> bool {
        let Some(norm) = normalize_known_vendor(vendor) else {
            return false;
        };
        let Ok(mut guard) = self.occupied.lock() else {
            return false;
        };
        guard.insert(norm)
    }
}

/// 规范化已知厂商名；空串、`其他`、`未知` 返回 `None`（严格盲审视为未知厂商，不得作为独立备选）。
pub(crate) fn normalize_known_vendor(vendor: &str) -> Option<String> {
    let trimmed = vendor.trim();
    if trimmed.is_empty()
        || trimmed == "其他"
        || trimmed == "未知"
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("other")
    {
        return None;
    }
    let canon = crate::hosts::normalize_vendor(trimmed);
    if canon.is_empty() || canon == "其他" || canon == "未知" {
        None
    } else {
        Some(canon.to_ascii_lowercase())
    }
}

/// 单次任务（整次 run 跨阶段/主备/修正轮）硬上限追踪器（不涉及美元核算）。
#[derive(Debug)]
pub(crate) struct RunBudget {
    max_model_calls: usize,
    max_paid_calls: usize,
    max_total_secs: u64,
    allow_paid_fallback: bool,
    started_at: Instant,
    model_calls: AtomicUsize,
    paid_calls: AtomicUsize,
}

impl RunBudget {
    pub(crate) fn new(
        max_model_calls: usize,
        max_paid_calls: usize,
        max_total_secs: u64,
        allow_paid_fallback: bool,
    ) -> Self {
        Self {
            max_model_calls: max_model_calls.clamp(1, 100),
            max_paid_calls: max_paid_calls.clamp(0, 50),
            max_total_secs: max_total_secs.clamp(60, 14_400),
            allow_paid_fallback,
            started_at: Instant::now(),
            model_calls: AtomicUsize::new(0),
            paid_calls: AtomicUsize::new(0),
        }
    }

    pub(crate) fn effective_paid_limit(&self) -> usize {
        if self.max_paid_calls > 0 {
            self.max_paid_calls
        } else if self.allow_paid_fallback {
            self.max_model_calls.min(50)
        } else {
            0
        }
    }

    /// 剩余任务墙钟时间，用于把每次外部调用超时钉死在 `max_total_secs` 内。
    pub(crate) fn remaining_duration(&self) -> Option<Duration> {
        let limit = Duration::from_secs(self.max_total_secs);
        limit.checked_sub(self.started_at.elapsed())
    }

    /// 发起一次外部模型调用前原子申请名额。超限时返回明确中文原因并拒绝启动。
    pub(crate) fn try_acquire(&self, is_paid: bool) -> Result<(), String> {
        let elapsed = self.started_at.elapsed().as_secs();
        if elapsed >= self.max_total_secs {
            return Err(format!(
                "已达单次任务累计时长上限（{} 秒）",
                self.max_total_secs
            ));
        }

        // 先占总调用名额（CAS 循环保证并发准确）
        loop {
            let current = self.model_calls.load(Ordering::SeqCst);
            if current >= self.max_model_calls {
                return Err(format!(
                    "已达单次任务最大模型调用次数上限（{} 次）",
                    self.max_model_calls
                ));
            }
            if self
                .model_calls
                .compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break;
            }
        }

        if is_paid {
            let paid_limit = self.effective_paid_limit();
            loop {
                let current = self.paid_calls.load(Ordering::SeqCst);
                if current >= paid_limit {
                    // 归还刚占的总调用名额
                    self.model_calls.fetch_sub(1, Ordering::SeqCst);
                    return Err(format!(
                        "已达按次计费调用上限（{} 次），需显式授权（--allow-paid-fallback）或提高 maxPaidCalls",
                        paid_limit
                    ));
                }
                if self
                    .paid_calls
                    .compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    break;
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (
            self.model_calls.load(Ordering::SeqCst),
            self.paid_calls.load(Ordering::SeqCst),
        )
    }
}

/// 零依赖标准 FIPS 180-4 SHA-256（小写 64 位十六进制串），供 `--dry-run` `plan_hash` 使用。
pub(crate) fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut data = Vec::with_capacity(input.len() + 72);
    data.extend_from_slice(input);
    data.push(0x80);
    while (data.len() % 64) != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in data.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn classify_splits_transient_429_from_cycle_quota_and_local_errors() {
        let (c1, _) = classify_failure("error", "HTTP 429: too many concurrent requests", "", Some(1));
        assert_eq!(c1, ErrorClass::TransientRateLimit);

        let (c2, h2) = classify_failure("error", "HTTP 429: usage limit reached, retry-after: 30 minutes", "", Some(1));
        assert_eq!(c2, ErrorClass::QuotaExhausted);
        assert!(h2.and_then(|h| h.resets_at).is_some());

        let (c3, _) = classify_failure("error", "402 insufficient balance", "", Some(1));
        assert_eq!(c3, ErrorClass::QuotaExhausted);

        let (c4, _) = classify_failure("identity_mismatch", "", "响应模型不符", Some(0));
        assert_eq!(c4, ErrorClass::ModelOrIdentityBroken);

        let (c5, _) = classify_failure("error", "HTTP 404: model_not_found", "", Some(1));
        assert_eq!(c5, ErrorClass::ModelOrIdentityBroken);

        let (c6, _) = classify_failure("cancelled", "", "派发已取消", None);
        assert_eq!(c6, ErrorClass::LocalOrRequestFatal);

        let (c7, _) = classify_failure("error", "", "启动 claude 失败：找不到文件", None);
        assert_eq!(c7, ErrorClass::LocalOrRequestFatal);

        let (c8, _) = classify_failure("timeout", "", "执行超过 600 秒", None);
        assert_eq!(c8, ErrorClass::TransientInfra);
    }

    #[test]
    fn transient_429_does_not_fan_out_to_billing_source_and_local_error_never_records() {
        let mut store = ChannelHealthStore::default();
        let now_ms = 1_800_000_000_000_i64;

        // 本地错严禁记入
        assert!(apply_failure_to_store(
            &mut store,
            "pi:qwen-token-plan-cn:glm-5",
            "qwen-token-plan-cn",
            ErrorClass::LocalOrRequestFatal,
            "派发已取消",
            None,
            now_ms,
        )
        .is_none());
        assert!(store.entries.is_empty());

        // 瞬时并发 429 只冷却当前模型，不写 billing_cooldowns
        let note = apply_failure_to_store(
            &mut store,
            "pi:qwen-token-plan-cn:glm-5",
            "qwen-token-plan-cn",
            ErrorClass::TransientRateLimit,
            "HTTP 429 concurrent limit",
            None,
            now_ms,
        );
        assert!(note.is_some());
        assert!(store.billing_cooldowns.is_empty());
        assert!(active_cooldown_reason(
            &store,
            "pi:qwen-token-plan-cn:glm-5",
            "qwen-token-plan-cn",
            now_ms + 1_000
        )
        .is_some());
        assert!(active_cooldown_reason(
            &store,
            "pi:qwen-token-plan-cn:kimi-k2.7",
            "qwen-token-plan-cn",
            now_ms + 1_000
        )
        .is_none());

        // 明确周期额度耗尽才联动同 billing_source
        apply_failure_to_store(
            &mut store,
            "pi:qwen-token-plan-cn:glm-5",
            "qwen-token-plan-cn",
            ErrorClass::QuotaExhausted,
            "usage limit reached",
            None,
            now_ms,
        );
        assert!(active_cooldown_reason(
            &store,
            "pi:qwen-token-plan-cn:kimi-k2.7",
            "qwen-token-plan-cn",
            now_ms + 1_000
        )
        .is_some());
    }

    #[test]
    fn consecutive_infra_failures_trip_on_second_failure_and_reset_on_success() {
        let mut store = ChannelHealthStore::default();
        let now_ms = 1_800_000_000_000_i64;
        let key = "codex::gpt-6.3-astra";
        assert!(apply_failure_to_store(&mut store, key, "", ErrorClass::TransientInfra, "502", None, now_ms).is_none());
        assert!(active_cooldown_reason(&store, key, "", now_ms + 1_000).is_none());

        let note = apply_failure_to_store(&mut store, key, "", ErrorClass::TransientInfra, "503", None, now_ms + 2_000);
        assert!(note.is_some());
        assert!(active_cooldown_reason(&store, key, "", now_ms + 3_000).is_some());

        apply_success_to_store(&mut store, key);
        assert!(active_cooldown_reason(&store, key, "", now_ms + 4_000).is_none());
        assert_eq!(store.entries[key].consecutive_failures, 0);
    }

    #[test]
    fn stage_vendor_registry_reserves_atomically_and_rejects_unknown() {
        let reg = StageVendorRegistry::new(["Anthropic", "OpenAI"]);
        assert!(!reg.try_reserve("anthropic"));
        assert!(!reg.try_reserve(""));
        assert!(!reg.try_reserve("未知"));
        assert!(!reg.try_reserve("其他"));
        assert!(reg.try_reserve("Google"));
        assert!(!reg.try_reserve("Google"));
    }

    #[test]
    fn run_budget_enforces_model_and_paid_call_caps() {
        let budget = RunBudget::new(3, 0, 3600, false);
        assert!(budget.try_acquire(false).is_ok());
        // 未授权按次计费直接拒发，且不消耗总调用名额
        assert!(budget.try_acquire(true).is_err());
        assert_eq!(budget.counts(), (1, 0));
        assert!(budget.try_acquire(false).is_ok());
        assert!(budget.try_acquire(false).is_ok());
        assert!(budget.try_acquire(false).is_err());
        assert_eq!(budget.counts(), (3, 0));

        let paid_budget = RunBudget::new(5, 1, 3600, false);
        assert!(paid_budget.try_acquire(true).is_ok());
        assert!(paid_budget.try_acquire(true).is_err());
        assert_eq!(paid_budget.counts(), (1, 1));
    }

    #[test]
    fn review_fixes_sanitize_secrets_preserve_longer_cooldown_and_classify_priority() {
        let cleaned = truncate_reason(
            r#"POST socks5://user:pw@relay.example/v1?api_key=abc failed: {\"api_key\":\"escsecret99\",\"Authorization\":\"Bearer topsecret\",\"key\":\"sk-live123456\"}"#,
        );
        assert!(!cleaned.contains("pw"), "{cleaned}");
        assert!(!cleaned.contains("api_key=abc"), "{cleaned}");
        assert!(!cleaned.contains("escsecret99"), "{cleaned}");
        assert!(!cleaned.contains("topsecret"), "{cleaned}");
        assert!(!cleaned.contains("sk-live123456"), "{cleaned}");

        // HTTP 402 变体与无短窗词的 429 quota exceeded 归类为周期额度耗尽
        let (c_402_var, _) = classify_failure("error", "API Error: 402 Payment Required", "api error", Some(1));
        assert_eq!(c_402_var, ErrorClass::QuotaExhausted);
        let (c_429_quota, _) = classify_failure("error", "HTTP 429 Too Many Requests: quota exceeded", "rate limit", Some(1));
        assert_eq!(c_429_quota, ErrorClass::QuotaExhausted);

        // 请求号含 402 的 429 与每分钟配额限流不得误判为周期额度耗尽
        let (c_req402, _) = classify_failure(
            "error",
            "HTTP 429 too many concurrent requests, request id req_8402ab",
            "rate limit",
            Some(1),
        );
        assert_eq!(c_req402, ErrorClass::TransientRateLimit);
        let (c_rpm, _) = classify_failure(
            "error",
            "HTTP 429 Quota exceeded for requests per minute",
            "rate limit",
            Some(1),
        );
        assert_eq!(c_rpm, ErrorClass::TransientRateLimit);

        let mut store = ChannelHealthStore::default();
        let now_ms = Local::now().timestamp_millis();
        apply_failure_to_store(
            &mut store,
            "pi:p:m",
            "p",
            ErrorClass::ModelOrIdentityBroken,
            "model_not_found",
            None,
            now_ms,
        );
        let until_24h = store.entries["pi:p:m"].cooldown_until.clone().unwrap();
        apply_failure_to_store(
            &mut store,
            "pi:p:m",
            "p",
            ErrorClass::TransientRateLimit,
            "HTTP 429 too many requests",
            None,
            now_ms + 1_000,
        );
        assert_eq!(store.entries["pi:p:m"].cooldown_until.as_deref(), Some(until_24h.as_str()));
        apply_success_to_store(&mut store, "pi:p:m");
        assert_eq!(store.entries["pi:p:m"].cooldown_until.as_deref(), Some(until_24h.as_str()));

        let (c_bal, _) = classify_failure(
            "error",
            r#"{"type":"invalid_request_error","message":"Your credit balance is too low"}"#,
            "api error",
            Some(1),
        );
        assert_eq!(c_bal, ErrorClass::QuotaExhausted);

        let (c_quota, _) = classify_failure(
            "error",
            "HTTP 429 Too Many Requests: insufficient_quota, exceeded your current quota",
            "rate limit",
            Some(1),
        );
        assert_eq!(c_quota, ErrorClass::QuotaExhausted);

        let (c_model, _) = classify_failure(
            "error",
            r#"{"type":"invalid_request_error","code":"model_not_found"}"#,
            "api error",
            Some(1),
        );
        assert_eq!(c_model, ErrorClass::ModelOrIdentityBroken);
    }
}
