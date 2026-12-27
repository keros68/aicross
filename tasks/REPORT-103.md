# REPORT-103 选人下拉显示实际模型，agy 的思考档位归到「思考」

## 改了什么

- 选人下拉：别名后带实际模型（`opus · claude-opus-5-6`），可按型号搜索；已选项只显示实际模型，悬停看别名。
- `src-ui/src/config/model-level.ts`：合并 agy 同型号的各档位，「思考」列出该型号有的档位。换型号时沿用当前思考强度，没有这一档时取更低的最近一档。
- `claude_effort`：「超高」在模型目录写明支持时传 `xhigh`，否则传 `high`。
- 别名兜底表：opus、sonnet 更新到 5.6。

- skill `dispatch.py`：没写 `--timeout` 时 agy 每路等 1800 秒，其他通道仍是 480 秒；`--go` 前的提示、SKILL.md 与 `channels.md` 同步。引擎默认值已是 1800 秒，没有改。依据是历史记录里 `gemini-4-carbon-high` 三次成功的耗时：849、1231、1518 秒。

## 验证

- `npm run build`、`npx eslint src/config` 通过；`npx vitest run`：292 项通过。
- `cargo test`（macOS）：844 项通过，11 项忽略。
- 无头 Chrome 加本机真实资源库与配置（写入走桩）：选 `gemini-4-carbon`，「思考」列低 / 中 / 高，保存的是 `gemini-4-carbon-high`。
- 真机：`claude -p --model claude-sonnet-5-6 --effort xhigh` 正常返回。

## 没做 / 不确定

- 没有用 Carbon 实际跑一次超过 8 分钟的派发。
- 没有打包安装，也没有在 Windows 上运行。
- 备选下拉没有配套的「思考」，仍逐个列出各档位；「本机模型」页也按 `agy models` 原样列出。
