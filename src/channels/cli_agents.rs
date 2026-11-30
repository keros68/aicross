//! 支持清单里新增 agent 的一次性 CLI 通道（TASK-61 / TASK-91），与
//! `build_invocation_spec` 里的 claude / codex / kimi / pi 并列。prompt 只走
//! stdin（或文件引用），绝不走 argv 多行。
//!
//! - Antigravity（`agy`）：已于 TASK-91 下线自动派发通道，调用前直接返回停用原因。
//! - Cursor / CodeBuddy / Copilot / Qoder：命令模板只照官方文档写，本机没装、
//!   没跑通；prompt 经 stdin 或文件传入的方式也没核实，所以派发直接失败并
//!   提示「未实测通道」，不猜。真机核实后把对应项改成实际的 stdin 用法。

use super::{nonempty_error, ChannelOutput, InvocationSpec, Usage};
use crate::process::ProcessResult;
use serde_json::Value;
use std::time::Duration;

/// 是不是本模块接管的 agent。
pub(super) fn handles(agent: &str) -> bool {
    matches!(agent, "agy" | "cursor" | "codebuddy" | "copilot" | "qoder")
}

/// 拼命令：Antigravity 已下线直接拒发；未实测四家返回模板说明。
pub(super) fn spec(
    agent: &str,
    model: &str,
    _thinking: &str,
    blind: bool,
    _prompt: &str,
    _timeout: Duration,
) -> Result<InvocationSpec, String> {
    if crate::agent_catalog::is_retired_agy(agent) {
        return Err(crate::agent_catalog::AGY_RETIRED_REASON.to_string());
    }
    if !blind {
        let reason = crate::agent_catalog::blind_only_reason(agent)
            .unwrap_or(crate::agent_catalog::UNTESTED_BLIND_ONLY);
        return Err(reason.to_string());
    }
    if model.trim().is_empty() {
        return Err(format!("{agent} 通道缺少模型"));
    }
    Err(untested_error(agent, model))
}

/// 实际生效的思考强度：pi 落在本地目录不支持的档位时贴近到最近支持档；其余原样返回。
pub(crate) fn effective_thinking(agent: &str, provider: &str, model: &str, thinking: &str) -> String {
    if super::normalize_agent(agent.trim()).eq_ignore_ascii_case("pi") {
        return read_pi_catalog().map_or_else(|| thinking.to_string(), |catalog| {
            effective_pi_thinking(&catalog, provider, model, thinking)
        });
    }
    thinking.to_string()
}

fn read_pi_catalog() -> Option<Value> {
    let path = dirs::home_dir()?.join(".pi/agent/models-store.json");
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn effective_pi_thinking(catalog: &Value, provider: &str, model: &str, thinking: &str) -> String {
    let (level, adjusted) = resolve_pi_thinking(catalog, provider, model, thinking);
    if adjusted { format!("已调整为：{level}") } else { thinking.to_string() }
}

fn resolve_pi_thinking(catalog: &Value, provider: &str, model_id: &str, requested: &str) -> (String, bool) {
    const LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
    let min_medium = requested.starts_with("已调整为：") && requested.strip_prefix("已调整为：") == Some("中");
    let requested = requested.strip_prefix("已调整为：").unwrap_or(requested);
    let old = super::pi_thinking(requested);
    let Some(model) = catalog.get(provider).and_then(|p| p.get("models")).and_then(Value::as_array)
        .and_then(|models| models.iter().find(|m| m.get("id").and_then(Value::as_str) == Some(model_id))) else { return (old.into(), false) };
    let Some(reasoning) = model.get("reasoning").and_then(Value::as_bool) else { return (old.into(), false) };
    let supported: Vec<&str> = if !reasoning { vec!["off"] } else {
        let map = model.get("thinkingLevelMap").and_then(Value::as_object);
        LEVELS.into_iter().filter(|level| {
            map.and_then(|m| m.get(*level)).is_none_or(|v| !v.is_null())
                && (!matches!(*level, "xhigh" | "max") || map.is_some_and(|m| m.contains_key(*level)))
        }).collect()
    };
    if supported.contains(&old) { return (old.into(), false); }
    let index = LEVELS.iter().position(|l| *l == old).unwrap_or(3);
    let higher = || supported.iter().find(|l| LEVELS.iter().position(|x| *x == **l).unwrap_or(0) > index);
    let lower = || supported.iter().rev().find(|l| LEVELS.iter().position(|x| *x == **l).unwrap_or(0) < index && (**l != "off" || old == "off"));
    // 多步执行任务拉高到不低于「中」时，若模型缺 medium 优先选更高的 supported 档位（如 high），避免又掉回 low。
    let chosen = if min_medium {
        higher().or_else(lower)
    } else {
        lower().or_else(higher)
    }
    .copied()
    .unwrap_or("off");
    (chosen.into(), chosen != old)
}

/// TASK-74：粗略启发式，用于「执行位置遇到多步任务时思考不低于中」。
/// 满足下列任一条即视为超过一步：
/// 1. 在非代码块区域内，以步骤编号开头的非空行不少于 2 行（如 `1.`、`2)`、`1、`、`(1)`、`（1）`、`一、`、`第1步`、`步骤1`）；
/// 2. 文本中出现至少 2 个带常见扩展名的不同文件/路径（忽略大小写，统一 `/` 分隔）。
/// 注意：这是粗略启发式，不解析语义。
pub(crate) fn is_multi_step_task(text: &str) -> bool {
    use regex::Regex;
    use std::collections::HashSet;
    use std::sync::OnceLock;

    static STEP_LINE: OnceLock<Regex> = OnceLock::new();
    static FILE_TOKEN: OnceLock<Regex> = OnceLock::new();
    let step_re = STEP_LINE.get_or_init(|| {
        Regex::new(
            r"^\s*(?:\d+\s*[.)、]|[（(]\d+[)）]|[一二三四五六七八九十]+\s*、|第\s*[一二三四五六七八九十\d]+\s*步|步骤\s*\d+)\s*\S",
        )
        .expect("step line regex")
    });
    let file_re = FILE_TOKEN.get_or_init(|| {
        Regex::new(
            r"(?i)(?:^|[\s`(\[{\x22'：:，,、；;])([A-Za-z0-9_./\\-]+\.(?:rs|ts|tsx|js|jsx|mjs|cjs|py|json|toml|yaml|yml|md|html|css|scss|sh|ps1|cmd|bat|go|java|kt|c|cc|cpp|h|hpp|sql|vue|svelte))\b",
        )
        .expect("file token regex")
    });

    let mut step_lines = 0usize;
    let mut files: HashSet<String> = HashSet::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && step_re.is_match(line) {
            step_lines += 1;
            if step_lines >= 2 {
                return true;
            }
        }
        for cap in file_re.captures_iter(line) {
            if let Some(m) = cap.get(1) {
                let norm = m.as_str().replace('\\', "/").to_ascii_lowercase();
                if files.insert(norm) && files.len() >= 2 {
                    return true;
                }
            }
        }
    }
    false
}

/// TASK-74：执行位置在多步任务下思考档位不低于「中」，提升时标「已调整为：中」。
pub(crate) fn apply_execution_thinking_floor(role: &str, task_text: &str, thinking: &str) -> String {
    let trimmed = thinking.trim();
    if role == "执行"
        && matches!(trimmed, "" | "关" | "off" | "minimal" | "低" | "low")
        && is_multi_step_task(task_text)
    {
        return "已调整为：中".to_string();
    }
    thinking.to_string()
}

/// 未实测四家的命令模板（按官方文档；prompt 的传入方式未核实，不含 prompt）。
/// - cursor：`cursor-agent -p --output-format json --model <M>`
///   https://docs.cursor.com/en/cli/headless
/// - codebuddy：`codebuddy -p --output-format json --model <M> --permission-mode plan`
///   https://www.workbuddy.ai/docs/cli
/// - copilot：`copilot -p … --model <M> --deny-tool write --deny-tool shell`（禁用写与命令类工具）
///   https://docs.github.com/en/copilot/how-tos/use-copilot-agents/use-copilot-cli
/// - qoder：`qodercli -p --model <档位>`
///   https://docs.qoder.com/cli/using-cli
pub(super) fn untested_template(agent: &str, model: &str) -> Vec<String> {
    let parts: Vec<&str> = match agent {
        "cursor" => vec!["cursor-agent", "-p", "--output-format", "json", "--model", model],
        "codebuddy" => vec![
            "codebuddy", "-p", "--output-format", "json", "--model", model,
            "--permission-mode", "plan",
        ],
        "copilot" => vec![
            "copilot", "-p", "…", "--model", model, "--deny-tool", "write", "--deny-tool", "shell",
        ],
        "qoder" => vec!["qodercli", "-p", "--model", model],
        _ => Vec::new(),
    };
    parts.into_iter().map(str::to_string).collect()
}

fn untested_error(agent: &str, model: &str) -> String {
    format!(
        "未实测通道：{agent} 的命令模板（{}）只照官方文档写，prompt 经 stdin 或文件传入的方式未核实，暂不派发",
        untested_template(agent, model).join(" ")
    )
}

/// 解析输出；None 表示不是本模块的 agent。
pub(super) fn parse(agent: &str, result: &ProcessResult) -> Option<Result<ChannelOutput, String>> {
    Some(match agent {
        "agy" => Err(crate::agent_catalog::AGY_RETIRED_REASON.to_string()),
        "cursor" | "codebuddy" => parse_result_json(result, agent),
        "copilot" | "qoder" => parse_plain_text(result, agent),
        _ => return None,
    })
}

/// cursor / codebuddy 的 `--output-format json`：单个结果对象，`result` 为正文，
/// `is_error` 为真即失败（与 claude -p 同形）。
fn parse_result_json(result: &ProcessResult, agent: &str) -> Result<ChannelOutput, String> {
    let value: Value = serde_json::from_str(result.stdout.trim())
        .map_err(|error| format!("{agent} 输出不是 JSON：{error}；{}", nonempty_error(result, "无输出")))?;
    let text = value
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if value.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(if text.is_empty() {
            format!("{agent} 返回错误")
        } else {
            text
        });
    }
    if text.is_empty() {
        return Err(format!("{agent} 未返回正文"));
    }
    let usage = value.get("usage").unwrap_or(&Value::Null);
    let field = |name: &str| usage.get(name).and_then(Value::as_u64).unwrap_or(0);
    Ok(ChannelOutput {
        text,
        usage: Usage {
            input: field("input_tokens"),
            output: field("output_tokens"),
            cache_read: field("cache_read_input_tokens"),
        },
        session_id: value
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        ..ChannelOutput::default()
    })
}

/// copilot / qoder 的 `-p` 默认纯文本输出：stdout 即正文。
fn parse_plain_text(result: &ProcessResult, agent: &str) -> Result<ChannelOutput, String> {
    if result.code.is_some_and(|code| code != 0) {
        return Err(nonempty_error(result, &format!("{agent} 退出码非零")));
    }
    let text = result.stdout.trim().to_string();
    if text.is_empty() {
        return Err(nonempty_error(result, &format!("{agent} 未返回正文")));
    }
    Ok(ChannelOutput {
        text,
        ..ChannelOutput::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn process(stdout: &str, code: Option<i32>) -> ProcessResult {
        ProcessResult {
            code,
            stdout: stdout.to_string(),
            stderr: String::new(),
            timed_out: false,
            truncated: false,
            stdout_truncated: false,
            timeout: Duration::from_secs(5),
            idle_timed_out: false,
            idle_timeout: None,
        }
    }

    #[test]
    fn task91_agy_channel_is_retired_and_refuses_dispatch() {
        for blind in [true, false] {
            let err = spec("agy", "gemini-4-carbon-low", "高", blind, "材料", Duration::from_secs(60))
                .unwrap_err();
            assert_eq!(err, crate::agent_catalog::AGY_RETIRED_REASON);
        }
        assert_eq!(
            parse("agy", &process("", Some(0))).unwrap().unwrap_err(),
            crate::agent_catalog::AGY_RETIRED_REASON
        );
    }

    #[test]
    fn pi_thinking_uses_nearest_supported_level_and_is_idempotent() {
        let catalog = json!({
            "supports_off": {"models": [{"id":"off", "reasoning":true, "thinkingLevelMap":{"off":true,"minimal":null,"low":null,"medium":null,"high":true,"xhigh":null,"max":true} }]},
            "sparse": {"models": [{"id":"sparse", "reasoning":true, "thinkingLevelMap":{"off":null,"minimal":null,"low":true,"medium":null,"high":true,"xhigh":null,"max":true} }]},
            "supports_medium": {"models": [{"id":"medium", "reasoning":true, "thinkingLevelMap":{"off":null,"minimal":null,"low":true,"medium":true,"high":true,"xhigh":null,"max":true} }]},
            "only_off": {"models": [{"id":"only_off", "reasoning":false}]}
        });
        let cases = [
            ("supports_off", "off", "关", "关", "off", false),
            ("supports_off", "off", "中", "已调整为：high", "high", true),
            ("sparse", "sparse", "关", "已调整为：low", "low", true),
            ("sparse", "sparse", "中", "已调整为：low", "low", true),
            ("sparse", "sparse", "高", "高", "high", false),
            ("sparse", "sparse", "低", "低", "low", false),
            ("supports_medium", "medium", "中", "中", "medium", false),
        ];
        for (provider, model, requested, expected_record, expected_arg, adjusted) in cases {
            let record = effective_pi_thinking(&catalog, provider, model, requested);
            assert_eq!(record, expected_record);
            assert_eq!(super::super::pi_thinking(&record), expected_arg);
            assert_eq!(resolve_pi_thinking(&catalog, provider, model, requested).1, adjusted);
        }
        assert_eq!(effective_pi_thinking(&catalog, "supports_medium", "medium", "超高"), "已调整为：high");
        let xhigh_catalog = json!({"p": {"models": [{"id": "m", "reasoning": true, "thinkingLevelMap": {"xhigh": true}}]}});
        assert_eq!(effective_pi_thinking(&xhigh_catalog, "p", "m", "超高"), "超高");
        let missing = effective_pi_thinking(&Value::Null, "missing", "m", "中");
        assert_eq!(missing, "中");
        assert_eq!(super::super::pi_thinking(&missing), "medium");
        assert!(!resolve_pi_thinking(&Value::Null, "missing", "m", "中").1);
        let prefixed = "已调整为：low";
        assert_eq!(effective_pi_thinking(&catalog, "sparse", "sparse", prefixed), prefixed);
        assert_eq!(effective_pi_thinking(&catalog, "supports_off", "off", "low"), "已调整为：high");
        assert_eq!(effective_pi_thinking(&catalog, "supports_off", "off", "high"), "high");
        assert_eq!(super::super::pi_thinking("off"), "off");
        assert_eq!(super::super::pi_thinking("high"), "high");
        let adjusted = effective_pi_thinking(&catalog, "supports_off", "off", "已调整为：medium");
        assert_eq!(adjusted, "已调整为：high");
        let changed_model = effective_pi_thinking(&catalog, "only_off", "only_off", &adjusted);
        assert_eq!(changed_model, "已调整为：off");
        assert_eq!(effective_pi_thinking(&catalog, "only_off", "only_off", &changed_model), changed_model);
    }

    #[test]
    fn task61_new_agents_refuse_non_blind_seats() {
        for agent in ["cursor", "codebuddy", "copilot", "qoder"] {
            let error = spec(agent, "m", "中", false, "p", Duration::from_secs(5)).unwrap_err();
            assert_eq!(error, crate::agent_catalog::blind_only_reason(agent).unwrap());
        }
    }

    #[test]
    fn task61_untested_agents_fail_with_template_in_message() {
        let cases = [
            ("cursor", "auto", "cursor-agent -p --output-format json --model auto"),
            (
                "codebuddy",
                "gpt-5",
                "codebuddy -p --output-format json --model gpt-5 --permission-mode plan",
            ),
            (
                "copilot",
                "gpt-5",
                "copilot -p … --model gpt-5 --deny-tool write --deny-tool shell",
            ),
            ("qoder", "performance", "qodercli -p --model performance"),
        ];
        for (agent, model, template) in cases {
            assert_eq!(untested_template(agent, model).join(" "), template);
            let error = spec(agent, model, "中", true, "多行\n材料", Duration::from_secs(5)).unwrap_err();
            assert!(error.starts_with("未实测通道"), "{error}");
            assert!(error.contains(template), "{error}");
        }
    }

    #[test]
    fn task61_parse_untested_outputs_with_fake_results() {
        let json = "{\"type\":\"result\",\"is_error\":false,\"result\":\"答案\",\"session_id\":\"s1\",\"usage\":{\"input_tokens\":7,\"output_tokens\":2}}";
        for agent in ["cursor", "codebuddy"] {
            let output = parse(agent, &process(json, Some(0))).unwrap().unwrap();
            assert_eq!(output.text, "答案");
            assert_eq!(output.session_id, "s1");
            assert_eq!(output.usage.input, 7);
        }
        let error = parse("cursor", &process("{\"is_error\":true,\"result\":\"boom\"}", Some(1)))
            .unwrap()
            .unwrap_err();
        assert_eq!(error, "boom");
        assert!(parse("codebuddy", &process("not json", Some(0))).unwrap().is_err());
        for agent in ["copilot", "qoder"] {
            let output = parse(agent, &process("  纯文本回答\n", Some(0))).unwrap().unwrap();
            assert_eq!(output.text, "纯文本回答");
            assert!(parse(agent, &process("", Some(0))).unwrap().is_err());
            assert!(parse(agent, &process("x", Some(2))).unwrap().is_err());
        }
        assert!(parse("claude", &process("", Some(0))).is_none());
    }

    #[test]
    fn task74_multi_step_heuristic_and_thinking_floor() {
        assert!(is_multi_step_task("1. 修改入口\n2. 补充测试"));
        assert!(is_multi_step_task("请修改 src/a.rs 与 src\\b.rs"));
        assert!(!is_multi_step_task("请反复核对 src/a.rs 和 SRC\\A.RS"));
        assert!(!is_multi_step_task("检查这段代码块：\n```md\n1. 示例步骤一\n2. 示例步骤二\n```"));
        assert!(!is_multi_step_task("只检查这一句话"));

        assert_eq!(apply_execution_thinking_floor("执行", "1. 第一步\n2. 第二步", "低"), "已调整为：中");
        assert_eq!(apply_execution_thinking_floor("执行", "1. 第一步\n2. 第二步", "高"), "高");
        assert_eq!(apply_execution_thinking_floor("执行", "1. 第一步\n2. 第二步", "超高"), "超高");
        assert_eq!(apply_execution_thinking_floor("验收", "1. 第一步\n2. 第二步", "低"), "低");
        assert_eq!(apply_execution_thinking_floor("执行", "单步检查", "关"), "关");

        let catalog = serde_json::json!({
            "demo": {
                "models": [
                    {
                        "id": "m-no-med",
                        "reasoning": true,
                        "thinkingLevelMap": {
                            "off": null,
                            "minimal": null,
                            "low": "low",
                            "medium": null,
                            "high": "high"
                        }
                    }
                ]
            }
        });
        assert_eq!(resolve_pi_thinking(&catalog, "demo", "m-no-med", "已调整为：中"), ("high".into(), true));
        assert_eq!(resolve_pi_thinking(&catalog, "demo", "m-no-med", "中"), ("low".into(), true));
        assert_eq!(effective_pi_thinking(&catalog, "demo", "m-no-med", "已调整为：中"), "已调整为：high");
        assert_eq!(effective_pi_thinking(&catalog, "demo", "m-no-med", "中"), "已调整为：low");
        assert_eq!(effective_pi_thinking(&catalog, "unknown", "m", "已调整为：中"), "已调整为：中");
    }
}
