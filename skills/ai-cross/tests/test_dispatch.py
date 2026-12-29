# dispatch.py 单元测试。纯标准库,各通道的输出用真机抓到的形状伪造,不跑任何 CLI、不发网络请求。
# 跑法: python -m unittest discover -s tests  (在 skill 目录下)
import argparse
import json
import os
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, os.path.dirname(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "references"))
import dispatch
import inventory
from test_inventory import Base

SECRET_ENV = "env-SECRET-NEVER-WRITTEN"


def jl(*events):
    return "\n".join(json.dumps(e, ensure_ascii=False) for e in events) + "\n"


def pi_out(text="发现两处问题", served=None, stop="stop", thinking_only=False, model="glm-5.3"):
    content = [{"type": "thinking", "thinking": "草稿里的答案"}]
    if not thinking_only:
        content.append({"type": "text", "text": text})
    msg = {"role": "assistant", "content": content, "provider": "zai-coding-cn", "model": model,
           "usage": {"input": 508, "output": 9, "cacheRead": 3}, "stopReason": stop}
    if served:
        msg["responseModel"] = served
    if stop == "error":
        msg["errorMessage"] = "403 AccessDenied.Unpurchased"
    return jl({"type": "agent_start"}, {"type": "message_end", "message": {"role": "user", "content": []}},
              {"type": "message_end", "message": msg}, {"type": "agent_settled"})


CODEX_OUT = jl({"type": "thread.started", "thread_id": "t"},
               {"type": "item.completed", "item": {"type": "agent_message", "text": "空列表会除零"}},
               {"type": "item.completed", "item": {"type": "agent_message", "text": ""}},
               {"type": "turn.completed", "usage": {"input_tokens": 77438, "cached_input_tokens": 57600, "output_tokens": 35}})
CLAUDE_OUT = json.dumps({"is_error": False, "result": "没有发现问题", "usage": {
    "input_tokens": 10, "cache_creation_input_tokens": 2285, "cache_read_input_tokens": 4286, "output_tokens": 119}})


class DBase(Base):
    def setUp(self):
        super().setUp()
        self.save()
        self.project = self.home / "proj"
        self.project.mkdir()
        (self.project / "AGENTS.md").write_text("我方结论：这段代码没问题", encoding="utf-8")
        self.material = self.home / "avg.py"
        self.material.write_text("def average(nums):\n    return sum(nums) / len(nums)\n", encoding="utf-8")
        self.calls = []

    def fake(self, outputs):
        """按命令里出现的关键字返回伪造输出;记录每次调用的 (cmd, cwd, stdin)。"""
        def run_process(cmd, cwd, timeout, stdin_text=None, **kwargs):
            self.calls.append((cmd, cwd, stdin_text))
            for key, (code, out, err) in outputs.items():
                if any(key in str(part) for part in cmd):
                    return code, out, err, None
            return 0, "", "", None
        return mock.patch.object(dispatch, "run_process", run_process)

    def review(self, outputs=None, **over):
        args = dict(host="claude-code", file=[str(self.material)], text_file=None, kind="code", author=None,
                    n=None, entry=None, tier=None, thinking="high", project=str(self.project), timeout=5,
                    json=False, full=False, go=False)
        args.update(over)
        with self.fake(outputs or {}):
            return self.call(dispatch.cmd_review, **args)

    def traces(self):
        return sorted((self.project / ".aicross" / "runs").glob("*/*.md"))


class TestReview(DBase):
    def test_model_override_rejects_multiple_reviewers_and_preserves_manifest(self):
        code, _, err = self.review(n=2, model="custom-model")
        self.assertEqual(code, 2)
        self.assertIn("单路", err)
        self.assertEqual(self.calls, [])
        before = inventory.manifest_path().read_bytes()
        code, out, err = self.review({"--provider": (0, pi_out(model="custom-model"), "")},
                                    entry=["pi-zai-coding-cn.zhipu"], model="custom-model", go=True)
        self.assertEqual(code, 0, err)
        self.assertEqual(inventory.manifest_path().read_bytes(), before)
        self.assertIn("custom-model", out)

    def test_without_go_sends_nothing(self):
        code, out, _ = self.review()
        self.assertEqual(code, 0)
        self.assertEqual(self.calls, [])
        self.assertIn("路由决策行", out)
        self.assertIn("盲审 → Zhipu glm-5.3（经 pi） ｜ 高档 · thinking=高", out)
        self.assertNotIn("新模型", out)                            # 检查新模型的提醒不进每次派发
        self.assertIn("尚未发送", out)
        self.assertFalse((self.project / ".aicross").exists())

    def test_same_name_materials_labeled_by_relative_path(self):
        files = []
        for skill in ("alpha", "beta"):
            path = self.project / "skills" / skill / "README.md"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"# {skill}\n", encoding="utf-8")
            files.append(str(path))
        outside = self.home / "outside.md"
        outside.write_text("x\n", encoding="utf-8")
        text, names = dispatch.read_materials(files + [str(outside)], base=self.project)
        self.assertEqual(names[:2], ["skills/alpha/README.md", "skills/beta/README.md"])
        self.assertEqual(names[2], str(outside.resolve()))       # 不在项目下用绝对路径
        self.assertIn("===== 文件：skills/beta/README.md =====", text)
        code, out, _ = self.review(file=files)
        self.assertEqual(code, 0)
        self.assertIn("skills/alpha/README.md", out)

    def test_go_runs_blind_and_leaves_trace(self):
        code, out, _ = self.review({"--provider": (0, pi_out(), "")}, go=True)
        self.assertEqual(code, 0)
        cmd, cwd, stdin = self.calls[0]
        # 盲审目录在数据目录的 scratch 下,不在项目里;材料走 stdin
        self.assertTrue(Path(cwd).is_relative_to(self.home / "data" / "scratch"))
        self.assertFalse(Path(cwd).exists())                       # 用完即删
        self.assertIn("def average", stdin)
        self.assertNotIn("我方结论", stdin)                        # 项目里的结论不进 prompt
        for flag in ("--no-tools", "--no-context-files", "--no-extensions"):
            self.assertIn(flag, cmd)
        self.assertEqual(cmd[cmd.index("--thinking") + 1], "high")
        self.assertIn("发现两处问题", out)
        self.assertIn("本次派发小结", out)
        self.assertNotIn("照这个格式", out)
        self.assertNotIn("要你拍板", out)
        trace = self.traces()[0].read_text(encoding="utf-8")
        for needle in ('schema: "aicross-dispatch/2"', 'visibility: "盲"', 'isolation: "完整"', 'status: "ok"',
                       "tokens_in: 508", "## 任务全文", "def average", "## 原始输出", "发现两处问题"):
            self.assertIn(needle, trace)
        self.assertNotIn("草稿里的答案", trace)                    # 思考草稿不当答案
        self.assertEqual((self.project / ".aicross" / ".gitignore").read_text(encoding="utf-8"), "runs/\n")
        self.assertIn("审查意见分两节写", trace)                     # 两类结论的要求随模板发出
        self.assertIn("- 审查：Zhipu glm-5.3（经 pi，独立，", out)
        self.assertNotIn("账单", out)                              # 用量只在记录里
        smoke = {e["id"]: e["smoke"]["status"] for e in self.manifest()["entries"]}
        self.assertEqual(smoke["pi-zai-coding-cn.zhipu"], "ok")    # 成功的派发顺带刷新冒烟

    def test_two_vendors_and_partial_failure(self):
        outputs = {"--provider": (0, pi_out(), ""), "exec": (0, CODEX_OUT.replace("空列表会除零", ""), "boom")}
        code, out, _ = self.review(outputs, go=True, n=2)
        self.assertEqual(code, 0)                                  # 一路成功即 0
        self.assertIn("｜ error ｜", out)
        self.assertIn("只算第二意见", out)
        self.assertEqual(len(self.traces()), 2)                    # 失败的一路也留痕

    def test_go_shows_only_the_will_break_section(self):
        answer = ("未运行任何脚本。\n\n## 会出错\n\n1. 空列表会除零。\n   出错场景：average([]) 抛 ZeroDivisionError。\n\n"
                  "## 建议\n\n- 变量名 nums 可以更具体。\n")
        code, out, _ = self.review({"--provider": (0, pi_out(answer), "")}, go=True)
        self.assertEqual(code, 0)
        self.assertIn("未运行任何脚本", out)                        # 开头段留着：没运行、没做完的说明在这里
        self.assertIn("average([]) 抛 ZeroDivisionError", out)
        self.assertNotIn("变量名 nums", out)                       # 建议不进对话
        self.assertIn("「建议」一节", out)
        self.assertIn("另有 1 路的建议没有展开", out)
        self.assertIn("变量名 nums", self.traces()[0].read_text(encoding="utf-8"))   # 整篇在记录里
        code, out, _ = self.review({"--provider": (0, pi_out(answer), "")}, go=True, full=True)
        self.assertIn("变量名 nums", out)
        long = answer + "\n" + "长" * dispatch.ANSWER_CAP + "末尾标记"
        code, out, _ = self.review({"--provider": (0, pi_out(long), "")}, go=True, full=True)
        self.assertIn("末尾标记", out)                              # --full 不截断

    def test_answer_without_the_two_sections_is_shown_whole(self):
        self.assertIsNone(dispatch.split_answer("结论：没有问题。\n依据：逐行读过。"))
        self.assertEqual(dispatch.split_answer("**会出错**\n无\n\n**建议**\n无"), ("", "**会出错**\n无", "无"))
        lead, wrong, advice = dispatch.split_answer("总评\n### 一、会出错：\nA\n这一条会出错的原因是……\n### 二、建议\nB")
        self.assertEqual((lead, advice), ("总评", "B"))
        self.assertIn("这一条会出错的原因", wrong)                   # 正文里出现这三个字不当标题

    def test_failed_route_goes_to_the_back_until_it_succeeds(self):
        first = lambda: inventory.choose_reviewers(self.manifest(), "claude-code")["picked"][0]["id"]
        before = first()
        self.review({"--provider": (0, "", "boom")}, go=True)
        res = inventory.choose_reviewers(self.manifest(), "claude-code")
        self.assertNotEqual(res["picked"][0]["id"], before)
        self.assertTrue(any("已排到后面" in n and before in n for n in res["notes"]))
        self.review({"--provider": (0, pi_out(), "")}, go=True, entry=[before])
        self.assertEqual(first(), before)                          # 成功一次即恢复原来的顺序

    def test_quota_failure_moves_the_whole_subscription_back(self):
        data = self.manifest()
        ids = [e["id"] for e in data["entries"]]
        first, other = ids[0], ids[1]
        for e in data["entries"]:
            e["billing_source"] = "同一份订阅" if e["id"] in (first, other) else ""
        inventory.mark_failure(data, first, "429: usage limit reached")
        res = inventory.choose_reviewers(data, "kimi", n=len(ids))
        order = [p["id"] for p in res["picked"]]
        for late in (first, other):
            if late in order:                                      # 同厂商的本来就不选
                self.assertGreaterEqual(order.index(late), len(order) - 2)
        self.assertTrue(data["entries"][0]["last_failure"]["quota"])
        inventory.mark_failure(data, first, "超过 480 秒没有返回")      # 不是额度问题就只排它自己
        self.assertFalse(inventory.find_entry(data, first)["last_failure"]["quota"])

    def test_review_accepts_engine_task_kinds(self):
        code, out, _ = self.review({"--provider": (0, pi_out(), "")}, go=True, kind="backend")
        self.assertEqual(code, 0)
        self.assertIn(dispatch.TEMPLATES["code"], self.calls[0][2])
        prompt, _, _ = dispatch.build_prompt("docs", [str(self.material)], None)
        self.assertTrue(prompt.startswith(dispatch.TEMPLATES["general"]))

    def test_legacy_migration_runs_once_per_project(self):
        dispatch._MIGRATED.clear()
        with mock.patch.object(dispatch, "migrate_legacy") as migrate:
            dispatch.runs_root(self.project)
            dispatch.runs_root(self.project)
        self.assertEqual(migrate.call_count, 1)

    def test_all_failed_exits_1(self):
        code, out, _ = self.review({"--provider": (1, "", "network down")}, go=True)
        self.assertEqual(code, 1)
        self.assertIn("没有可用的结果", out)
        self.assertNotIn("要你拍板", out)                          # 没有结果就不给小结的骨架

    def test_named_entries_same_vendor_flagged(self):
        code, out, _ = self.review(entry=["codex.openai"])
        self.assertIn("OpenAI gpt-6.1-sol（经 codex）", out)
        self.assertNotIn("用户点名", out)                          # 用户自己点的名，不用再告诉他

    def test_no_material_and_no_reviewer(self):
        self.assertEqual(self.review(file=None)[0], 2)
        self.assertEqual(self.review(file=[str(self.home / "nope.py")])[0], 2)
        self.save({"entries": [{"channel": "claude", "tiers": {"low": "haiku"}}]}, replace=True)
        self.assertEqual(self.review()[0], 1)                      # 只有宿主同厂商,没人可派

    def test_project_guessed_from_material_when_cwd_is_elsewhere(self):
        src = self.project / "src"
        src.mkdir()
        (src / "a.py").write_text("x = 1\n", encoding="utf-8")
        elsewhere = self.home / "elsewhere"
        elsewhere.mkdir()
        old = os.getcwd()
        try:
            os.chdir(elsewhere)                                    # 当前目录不是项目，也没给 --project
            code, out, _ = self.review(file=[str(src / "a.py")], project=None)
            self.assertIn(str(self.project.resolve() / ".aicross" / "runs"), out)   # 往上找到带 AGENTS.md 的项目根
            os.chdir(self.project)
            code, out, _ = self.review(file=[str(src / "a.py")], project=None)
            self.assertIn(str(self.project.resolve() / ".aicross" / "runs"), out)   # 材料在当前目录下就用当前目录
        finally:
            os.chdir(old)

    def test_trace_never_contains_environment_values(self):
        with mock.patch.dict(os.environ, {"GLM_CODING_KEY": SECRET_ENV}):
            self.review({"--provider": (0, pi_out(), "")}, go=True)
        for path in (self.project / ".aicross" / "runs").rglob("*.md"):
            self.assertNotIn(SECRET_ENV, path.read_text(encoding="utf-8"))


class TestChannels(DBase):
    def pick(self, entry, tier="high"):
        return inventory.describe(inventory.find_entry(self.manifest(), entry), tier)

    def run_one(self, entry, output, thinking="high", prompt="材料"):
        with self.fake({"": output}):
            return dispatch.call(self.pick(entry), prompt, str(self.home), 5, thinking, str(self.home / "p.txt"))

    def test_codex_takes_last_non_empty_message(self):
        r = self.run_one("codex.openai", (0, CODEX_OUT, ""), thinking="mid")
        self.assertEqual((r["status"], r["answer"], r["tokens_in"], r["cache_read"]), ("ok", "空列表会除零", 77438, 57600))
        cmd = self.calls[0][0]
        self.assertIn('model_reasoning_effort="medium"', cmd)
        self.assertEqual(cmd[cmd.index("-s") + 1], "read-only")
        self.assertEqual(cmd[-1], "-")                             # prompt 走 stdin
        two = jl({"type": "item.completed", "item": {"type": "agent_message", "text": "1. 排序方向反了"}},
                 {"type": "item.completed", "item": {"type": "agent_message", "text": "审查已完成。"}})
        r = self.run_one("codex.openai", (0, two, ""))
        self.assertEqual(r["answer"], "1. 排序方向反了\n\n审查已完成。")   # 正文在前一条时不能只留收尾那句

    def test_claude_blind_flags_and_error_masquerade(self):
        r = self.run_one("claude.anthropic", (0, CLAUDE_OUT, ""))
        self.assertEqual((r["status"], r["answer"], r["tokens_in"]), ("ok", "没有发现问题", 6581))
        cmd = self.calls[0][0]
        self.assertIn("--restricted", cmd)
        self.assertIn("--no-session-persistence", cmd)
        self.assertEqual(cmd[cmd.index("--settings") + 1], '{"autoMemoryEnabled":false}')
        self.assertEqual(cmd[cmd.index("--tools") + 1], "")
        bad = json.dumps({"is_error": True, "api_error_status": 529, "result": "API Error: overloaded"})
        r = self.run_one("claude.anthropic", (0, bad, ""))
        self.assertEqual((r["status"], r["answer"]), ("error", ""))  # exit 0 也不把错误当回答

    def test_pi_rejects_thinking_only_and_reports_errors(self):
        self.assertEqual(self.run_one("pi-zai-coding-cn.zhipu", (0, pi_out(thinking_only=True), ""))["status"], "error")
        r = self.run_one("pi-zai-coding-cn.zhipu", (0, pi_out(stop="error"), ""))
        self.assertIn("Unpurchased", r["error"])

    def test_pi_multi_turn_keeps_every_text_block(self):
        def msg(content, stop):
            return {"type": "message_end", "message": {"role": "assistant", "content": content, "stopReason": stop,
                                                        "provider": "zai-coding-cn", "model": "glm-5.3",
                                                        "usage": {"input": 100, "output": 10}}}
        out = jl(msg([{"type": "toolCall"}], "toolUse"),
                 {"type": "message_end", "message": {"role": "toolResult", "content": [{"type": "text", "text": "文件内容"}]}},
                 msg([{"type": "text", "text": "未被调用：lerp"}, {"type": "toolCall"}], "toolUse"),
                 msg([{"type": "text", "text": "无法写入"}], "stop"))
        r = self.run_one("pi-zai-coding-cn.zhipu", (0, out, ""))
        self.assertEqual((r["status"], r["answer"], r["tokens_in"]), ("ok", "未被调用：lerp\n\n无法写入", 300))
        self.assertNotIn("文件内容", r["answer"])                   # 工具返回不算回答

    def test_pi_identity_mismatch_voids_the_answer(self):
        r = self.run_one("pi-zai-coding-cn.zhipu", (0, pi_out(served="glm-4.7"), ""))
        self.assertEqual(r["status"], "identity_mismatch")
        self.assertEqual(self.run_one("pi-zai-coding-cn.zhipu", (0, pi_out(served="GLM-5.3"), ""))["status"], "ok")
        self.assertEqual(dispatch.norm_model("GLM-5.3-Flash[1M]"), "glm-5.3-flash")

    def test_pi_truncated_output_is_not_success(self):
        for stop in ("length", "aborted"):
            r = self.run_one("pi-zai-coding-cn.zhipu", (0, pi_out(stop=stop), ""))
            self.assertEqual(r["status"], "error")
            self.assertIn(stop, r["error"])

    def test_pi_unsupported_level_does_not_silently_escalate(self):
        pick = {"channel":"pi:opencode-go", "model":"deepseek-v4-pro"}
        with mock.patch.object(dispatch, "pi_supported_thinking", return_value=["off","high","max"]), self.fake({}):
            r = dispatch.call_pi(pick, "input", str(self.home), 5, "mid")
            self.assertIn("不支持 medium", r["error"])
            self.assertFalse(self.calls)

    def test_cc_switch_goes_through_bridge(self):
        r = self.run_one("cc-switch-deepseek.deepseek", (0, "看起来没问题", "[usage] input=120 fresh=20 cache_create=0 cache_read=100 output=7\n"))
        self.assertEqual((r["status"], r["tokens_in"], r["cache_read"], r["tokens_out"]), ("ok", 120, 100, 7))
        cmd = self.calls[0][0]
        self.assertTrue(cmd[1].endswith("cc_switch.py"))
        self.assertEqual(cmd[cmd.index("--provider") + 1], "DeepSeek")
        self.assertIn("--task-file", cmd)                          # 材料不进命令行
        r = self.run_one("cc-switch-deepseek.deepseek", (8, "", "[API 错误] status=529"))
        self.assertEqual(r["status"], "error")

    def usage_rows(self):
        return [json.loads(line) for path in sorted((self.home / "data" / "usage").glob("*.jsonl"))
                for line in path.read_text(encoding="utf-8").splitlines()]

    def test_unsaved_sessions_leave_a_usage_record(self):
        self.run_one("codex.openai", (0, CODEX_OUT, ""))
        self.run_one("claude.anthropic", (0, CLAUDE_OUT, ""))
        per_model = json.dumps({"is_error": False, "result": "没有发现问题", "usage": {"input_tokens": 9},
                                "modelUsage": {"claude-haiku-5-5": {"inputTokens": 2, "outputTokens": 4,
                                                                    "cacheReadInputTokens": 7,
                                                                    "cacheCreationInputTokens": 25833}}})
        self.run_one("claude.anthropic", (0, per_model, ""))
        self.run_one("pi-zai-coding-cn.zhipu", (0, pi_out(), ""))
        self.run_one("cc-switch-deepseek.deepseek",
                     (0, "看起来没问题", "[usage] input=120 fresh=20 cache_create=0 cache_read=100 output=7\n"))
        rows = self.usage_rows()
        self.assertEqual([(r["agent"], r["provider"]) for r in rows],
                         [("codex", ""), ("claude", ""), ("claude", ""), ("pi", "zai-coding-cn"), ("claude", "DeepSeek")])
        parts = [tuple(r[k] for k in dispatch.USAGE_KEYS) for r in rows]
        self.assertEqual(parts, [(19838, 57600, 0, 35), (10, 4286, 2285, 119), (2, 7, 25833, 4),
                                 (508, 3, 0, 9), (20, 100, 0, 7)])
        self.assertEqual(rows[2]["model"], "claude-haiku-5-5")      # 按实际应答的模型记
        self.assertTrue(all(r["schema"] == "aicross-usage/1" and len(r["id"]) == 32 for r in rows))
        self.assertEqual(len({r["id"] for r in rows}), len(rows))
        self.assertFalse(any("answer" in r or "prompt" in r for r in rows))

    def test_saved_sessions_and_empty_calls_leave_no_usage_record(self):
        self.run_one("codex.openai", (1, "", "boom"))               # 没有用量的失败调用
        agy = inventory.describe({"id": "agy.google", "channel": "agy", "kind": "cli", "vendor": "Google",
                                  "billing": "subscription", "tiers": {"high": "gemini-3.8-flash-high"}}, "high")
        done = jl({"event": "result", "result": {"status": "SUCCESS", "response": "有除零风险",
                                                 "usage": {"input_tokens": 50, "output_tokens": 5}}})
        with self.fake({"": (0, done, "")}):                        # agy 的会话由它自己保存
            r = dispatch.call(agy, "材料", str(self.home), 5, "high", str(self.home / "p.txt"))
        self.assertEqual((r["status"], r["tokens_in"]), ("ok", 50))
        self.assertEqual(self.usage_rows(), [])

    def test_agy_empty_response_is_failure(self):
        agy = inventory.describe({"id": "agy.google", "channel": "agy", "kind": "cli", "vendor": "Google",
                                  "billing": "subscription", "tiers": {"high": "gemini-3.8-flash-high"}}, "high")
        ok = jl({"event": "init"}, {"event": "result", "result": {"status": "SUCCESS", "response": "有除零风险\n",
                                                               "usage": {"input_tokens": 11681, "output_tokens": 5}}})
        empty = jl({"event": "result", "result": {"status": "SUCCESS", "response": "", "usage": {}}})
        with self.fake({"": (0, ok, "")}):
            r = dispatch.call(agy, "材料", str(self.home), 120, "high", "p")
        self.assertEqual((r["status"], r["tokens_in"]), ("ok", 11681))
        self.assertEqual(json.loads(self.calls[0][2])["message"]["content"], "材料")   # stdin 是一行 NDJSON
        with self.fake({"": (0, empty, "")}):
            self.assertEqual(dispatch.call(agy, "材料", str(self.home), 120, "high", "p")["status"], "error")

    def test_agy_1_5_6_reads_files_passes_readonly_settings_and_parses_errors(self):
        agy = {"id": "agy.google", "channel": "agy", "kind": "cli", "vendor": "Google",
               "billing": "subscription", "tier": "mid", "model": "gemini-4-carbon-medium", "version": "1.5.6"}
        ok = jl({"event": "result", "result": {"status": "SUCCESS", "response": "PASS\n",
                                               "usage": {"input_tokens": 20, "output_tokens": 5}}})
        seen_settings = []

        def run_process(cmd, cwd, timeout, stdin_text=None, **kwargs):
            self.calls.append((cmd, cwd, stdin_text))
            spath = Path(cmd[cmd.index("--settings") + 1])
            seen_settings.append((spath, json.loads(spath.read_text(encoding="utf-8")), (Path(cwd) / "REQUEST.md").exists()))
            if (Path(cwd) / "REQUEST.md").exists():
                seen_request.append((Path(cwd) / "REQUEST.md").read_text(encoding="utf-8"))
            return 0, ok, "", None

        seen_request = []
        workdir = self.home / "blind-big"
        workdir.mkdir()
        with mock.patch.object(dispatch, "run_process", run_process):
            r = dispatch.call(agy, dispatch.NO_TOOLS + "A" * (205 * 1024), str(workdir), 120, "high", "p", blind=True, tools=False)
        self.assertEqual(r["status"], "ok")
        self.assertNotIn("不要使用任何工具", seen_request[0])        # 走文件时不带与「先读文件」相抵的那句
        self.assertIn("除读取本文件外", seen_request[0])
        spath, sjson, has_req = seen_settings[0]
        self.assertFalse(spath.exists(), "临时 settings 文件跑完应清理")
        self.assertNotIn(str(workdir), str(spath))
        self.assertEqual(sjson["permissions"]["deny"], ["write_file(*)", "command(*)", "mcp(*)"])
        self.assertTrue(has_req)
        self.assertIn("REQUEST.md", json.loads(self.calls[0][2])["message"]["content"])

        self.calls.clear()
        with self.fake({"": (0, ok, "")}):
            r2 = dispatch.call(agy, "只读任务", str(self.project), 120, "low", "p", blind=False, tools=True)
        self.assertEqual(r2["status"], "ok")
        self.assertIn("--settings", self.calls[0][0])

        long_jetski = "jetski: no output produced — " + ("x" * 350)
        empty = jl({"event": "result", "result": {"status": "SUCCESS", "response": "", "usage": {}}})
        with self.fake({"": (0, empty, f"other line\n{long_jetski}\n")}):
            r3 = dispatch.call(agy, "材料", str(self.home), 120, "low", "p")
        self.assertEqual(r3["status"], "error")
        self.assertIn("jetski: no output produced", r3["error"])
        self.assertLessEqual(len(r3["error"].split("：", 1)[1]), 300)

        limit_err = jl({"event": "result", "result": {"status": "ERROR", "response": "",
                                                      "error": "Your previous response was cut off because it exceeded the output token limit"}})
        with self.fake({"": (0, limit_err, "")}):
            r4 = dispatch.call(agy, "材料", str(self.home), 120, "high", "p")
        self.assertEqual((r4["status"], r4["error"]), ("error", "回答超过输出上限"))

    def test_agy_stale_manifest_version_falls_back_to_live_cli_version(self):
        fake_exe = self.home / "agy.exe"
        fake_exe.write_text("", encoding="utf-8")
        agy = {"id": "agy.google", "channel": "agy", "kind": "cli", "vendor": "Google",
               "billing": "subscription", "tier": "low", "model": "gemini-3.8-flash-low",
               "path": str(fake_exe), "version": "1.3.1"}
        ok = jl({"event": "result", "result": {"status": "SUCCESS", "response": "PASS\n",
                                               "usage": {"input_tokens": 10, "output_tokens": 2}}})
        seen_cmds = []

        def run_process(cmd, cwd, timeout, stdin_text=None, **kwargs):
            seen_cmds.append(list(cmd))
            return 0, ok, "", None

        dispatch._AGY_LIVE_VERSIONS.pop(str(fake_exe), None)
        with mock.patch.object(dispatch.inventory, "cli_version", return_value="1.5.9") as cli_ver, \
             mock.patch.object(dispatch, "run_process", run_process):
            r = dispatch.call(agy, "B" * (205 * 1024), str(self.home), 120, "low", "p", blind=True, tools=False)
        self.assertEqual(r["status"], "ok")
        self.assertEqual(cli_ver.call_count, 1)
        self.assertIn("--settings", seen_cmds[0])

    def test_agy_uses_blind_slots_and_project_flag(self):
        agy = {"id": "agy.google", "channel": "agy", "kind": "cli", "vendor": "Google",
               "billing": "subscription", "tier": "low", "model": "gemini-4-carbon-low", "version": "1.5.8"}
        ok = jl({"event": "result", "result": {"status": "SUCCESS", "response": "OK\n",
                                               "usage": {"input_tokens": 10, "output_tokens": 1}}})
        slot1 = inventory.data_root() / "blind" / "agy-1"
        slot1.mkdir(parents=True)
        (slot1 / "stale.txt").write_text("dirty", encoding="utf-8")
        seen = []

        def fake_run(cmd, cwd, timeout, stdin_text=None, **kwargs):
            seen.append((list(cmd), cwd, sorted(os.listdir(cwd))))
            Path(cwd, "out.txt").write_text("x", encoding="utf-8")
            return 0, ok, "", None

        with mock.patch.object(dispatch, "run_process", fake_run):
            r_blind = dispatch.call(agy, "材料", str(self.home / "unused"), 10, "low", "p", blind=True, tools=False)
            r_run_text = dispatch.call(agy, "材料", str(self.home / "unused2"), 10, "low", "p", blind=False, tools=False)
            r_run_dir = dispatch.call(agy, "材料", str(self.project), 10, "low", "p", blind=False, tools=True)

        self.assertEqual((r_blind["status"], r_run_text["status"], r_run_dir["status"]), ("ok", "ok", "ok"))
        self.assertEqual(seen[0][1:], (str(slot1), []))
        self.assertEqual(seen[1][1:], (str(slot1), []))
        self.assertEqual(seen[2][1], str(self.project))
        self.assertEqual(os.listdir(slot1), [])
        self.assertEqual(seen[0][0][seen[0][0].index("--project") + 1], "aicross")
        self.assertNotIn("--project", seen[1][0])
        self.assertNotIn("--project", seen[2][0])

        # 槽位 1 被占时拿到槽位 2
        with dispatch.agy_blind_slot(2) as (held, lock_err):
            self.assertIsNone(lock_err)
            self.assertEqual(held, slot1)
            seen.clear()
            with mock.patch.object(dispatch, "run_process", fake_run):
                r_slot2 = dispatch.call(agy, "材料", str(self.home), 2, "low", "p", blind=True, tools=False)
            self.assertEqual(r_slot2["status"], "ok")
            self.assertEqual(seen[0][1], str(inventory.data_root() / "blind" / "agy-2"))

        # 槽位 1 清不干净时跳过它，锁放开
        real_reset = dispatch._reset_dir

        def sticky_reset(path):
            real_reset(path)
            if path == slot1:
                (path / "held.txt").write_text("x", encoding="utf-8")

        with mock.patch.object(dispatch, "_reset_dir", sticky_reset):
            with dispatch.agy_blind_slot(2) as (got, lock_err):
                self.assertIsNone(lock_err)
                self.assertEqual(got, inventory.data_root() / "blind" / "agy-2")
                with dispatch.agy_blind_slot(2) as (again, _):
                    self.assertEqual(again, inventory.data_root() / "blind" / "agy-3")
        with dispatch.agy_blind_slot(2) as (free, _):
            self.assertEqual(free, slot1)

    def test_kimi_over_utf16_limit_writes_task_file_and_marks_unreported_usage(self):
        kimi = inventory.describe({"id": "kimi.moonshot", "channel": "kimi", "kind": "cli", "vendor": "Moonshot",
                                   "billing": "subscription", "tiers": {"high": "kimi-code/k3"}}, "high")
        out = jl(
            {"role": "meta", "type": "system.version", "version": "2.6.0"},
            {"role": "assistant", "content": "已读完"},
        )
        seen_task = {}
        long_prompt = ("字" * 24001) + "\n中段标记"

        def fake_long(cmd, cwd, timeout, stdin_text=None):
            seen_task["cmd"] = cmd
            seen_task["cwd"] = cwd
            seen_task["text"] = (Path(cwd) / "KIMI_TASK.md").read_text(encoding="utf-8")
            return 0, out, "", None

        with mock.patch.object(dispatch, "run_process", fake_long):
            r = dispatch.call(kimi, long_prompt, str(self.home), 5, "high", "p")
        self.assertEqual((r["status"], r["answer"]), ("ok", "已读完"))
        self.assertEqual((r["tokens_in"], r["tokens_out"], r["cache_read"]), ("未报告", "未报告", "未报告"))
        self.assertEqual(seen_task["cmd"][2], "完整任务在 KIMI_TASK.md，先读完再按其要求完成。")
        self.assertEqual(seen_task["text"], long_prompt)
        trace = dispatch.write_trace(self.home, "20261113-t", kimi, r, long_prompt, [], 0, Path(seen_task["cwd"]), "复核", True)
        self.assertIn('tokens_in: "未报告"', trace.read_text(encoding="utf-8"))
        out_with_usage = jl(
            {"role": "assistant", "content": "收到", "usage": {"input_tokens": 11, "output_tokens": 2, "cache_read_tokens": 3}},
        )
        with self.fake({"": (0, out_with_usage, "")}):
            r2 = dispatch.call(kimi, "短材料", str(self.home), 5, "high", "p")
        self.assertEqual((r2["status"], r2["answer"], r2["tokens_in"], r2["tokens_out"], r2["cache_read"]), ("ok", "收到", 11, 2, 3))
        self.assertEqual(self.calls[0][0][2], "短材料")

    def test_kimi_runs_in_one_fixed_emptied_dir(self):
        kimi = inventory.describe({"id": "kimi.moonshot", "channel": "kimi", "kind": "cli", "vendor": "Moonshot",
                                   "billing": "subscription", "tiers": {"high": "kimi-code/k3"}}, "high")
        fixed = inventory.data_root() / "kimi-oneshot"
        fixed.mkdir(parents=True)
        (fixed / "上一路留下的.md").write_text("我方结论", encoding="utf-8")
        seen = []
        out = jl({"role": "assistant", "content": "收到"})

        def fake_run(cmd, cwd, timeout, stdin_text=None):
            seen.append((cwd, sorted(os.listdir(cwd))))
            Path(cwd, "kimi写的.txt").write_text("x", encoding="utf-8")
            return 0, out, "", None

        with mock.patch.object(dispatch, "run_process", fake_run):
            for _ in range(2):
                self.assertEqual(dispatch.call(kimi, "短材料", str(self.home), 5, "high", "p")["status"], "ok")
        self.assertEqual(seen, [(str(fixed), [])] * 2)   # 两次同一目录，每次进去都是空的
        self.assertEqual(os.listdir(fixed), [])

    def test_kimi_blind_with_full_isolation_uses_a_no_tools_agent_file(self):
        entry = {"id": "kimi.moonshot", "channel": "kimi", "kind": "cli", "vendor": "Moonshot",
                 "billing": "subscription", "tiers": {"high": "kimi-code/k3"}}
        seen = []

        def fake_run(cmd, cwd, timeout, stdin_text=None):
            agent = Path(cmd[cmd.index("--agent-file") + 1]).read_text(encoding="utf-8") if "--agent-file" in cmd else None
            seen.append(agent)
            return 0, jl({"role": "assistant", "content": "收到"}), "", None

        with mock.patch.object(dispatch, "run_process", fake_run):
            dispatch.call(inventory.describe(dict(entry, isolation="partial"), "high"), "短材料", str(self.home), 5, "high", "p")
            full = inventory.describe(dict(entry, isolation="full"), "high")
            dispatch.call(full, "短材料", str(self.home), 5, "high", "p")
            dispatch.call(full, "长" * (dispatch.KIMI_UTF16_PROMPT_LIMIT + 1), str(self.home), 5, "high", "p")
        self.assertIsNone(seen[0])                       # 盘点记为部分的不加
        self.assertIn("\ntools: []\n---\n", seen[1])
        self.assertIn("  - Read\n  - Grep\n  - Glob\n---\n", seen[2])   # 要自己读任务文件时只留读文件的工具
        for agent in seen[1:]:
            self.assertNotIn("${base_prompt}", agent)
        self.assertEqual(list(inventory.data_root().glob("kimi-blind-agent-*.md")), [])   # 用完删掉

    def test_codex_blind_with_full_isolation_switches_config_home(self):
        entry = {"id": "codex.openai", "channel": "codex", "kind": "cli", "vendor": "OpenAI",
                 "billing": "subscription", "tiers": {"high": "gpt-6.1-sol"}}
        seen = []

        def fake_run(cmd, cwd, timeout, stdin_text=None, env_extra=None, **kwargs):
            seen.append((cmd, env_extra))
            return 0, CODEX_OUT, "", None

        real = self.home / "codex-real"
        real.mkdir()
        (real / "auth.json").write_text("{}", encoding="utf-8")
        try:
            os.symlink(real / "auth.json", self.home / "probe-link")
        except OSError:
            self.skipTest("这台机器建不了符号链接")
        with mock.patch.dict(os.environ, {"CODEX_HOME": str(real)}), mock.patch.object(dispatch, "run_process", fake_run):
            dispatch.call(inventory.describe(dict(entry, isolation="partial"), "high"), "材料", str(self.home), 5, "high", "p")
            dispatch.call(inventory.describe(dict(entry, isolation="full"), "high"), "材料", str(self.home), 5, "high", "p")
            home = inventory.data_root() / "codex-blind-home"
            self.assertEqual(Path(os.readlink(home / "auth.json")), real / "auth.json")
            self.assertEqual(sorted(os.listdir(home)), ["auth.json"])
        self.assertIsNone(seen[0][1])
        self.assertNotIn("--disable", seen[0][0])
        self.assertEqual(seen[1][1], {"CODEX_HOME": str(home)})
        off = ["shell_tool", "view_image"] + dispatch.CODEX_BLIND_OFF
        self.assertEqual(seen[1][0][1:2 + 2 * len(off)], ["exec"] + [a for f in off for a in ("--disable", f)])

        with mock.patch.dict(os.environ, {"CODEX_HOME": str(self.home / "没有登录")}), mock.patch.object(dispatch, "run_process", fake_run):
            r = dispatch.call(inventory.describe(dict(entry, isolation="full"), "high"), "材料", str(self.home), 5, "high", "p")
        self.assertEqual(r["status"], "error")
        self.assertIn("隔离配置目录建不起来", r["error"])
        self.assertEqual(len(seen), 2)                   # 建不起来就不派，不退回不隔离的调用

    def test_kimi_waits_for_lock_then_gives_up(self):
        kimi = inventory.describe({"id": "kimi.moonshot", "channel": "kimi", "kind": "cli", "vendor": "Moonshot",
                                   "billing": "subscription", "tiers": {"high": "kimi-code/k3"}}, "high")
        with dispatch.kimi_oneshot_dir(1) as (_, held_error):
            self.assertIsNone(held_error)
            with self.fake({}):
                r = dispatch.call(kimi, "短材料", str(self.home), 1, "high", "p")
        self.assertEqual((r["status"], self.calls), ("error", []))
        self.assertIn("另一路 kimi", r["error"])

    def test_manual_entry_is_skipped(self):
        manual = {"id": "manual-x.mistral", "channel": "manual:x", "kind": "manual", "vendor": "Mistral",
                  "billing": "per-call", "tier": "low", "model": "mistral-small"}
        self.assertEqual(dispatch.call(manual, "材料", str(self.home), 5, "high", "p")["status"], "skipped")

    def test_child_env_marks_peer(self):
        seen = {}

        def fake_run(cmd, **kw):
            seen.update(kw)
            return mock.Mock(returncode=0, stdout="x", stderr="")
        with mock.patch.object(dispatch.subprocess, "run", fake_run):
            dispatch.run_process(["x"], str(self.home), 5, "in")
        self.assertEqual(seen["env"]["AI_CROSS_PEER"], "1")
        self.assertEqual(seen["input"], "in")


class TestRedactAndGuards(DBase):
    def test_literals_redacted_code_untouched(self):
        text = ('password = "hunter22"\napi_key: \'sk-abcdefgh12345678\'\nexport GLM_API_KEY=abcdef123456\n'
                "Authorization: Bearer abcdefghijkl\nAKIAABCDEFGHIJKLMNOP\npostgres://bob:s3cret@db/x\n"
                "-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----\n"
                "token = get_token()\npassword = os.environ[\"PW\"]\n")
        out, hits = dispatch.redact(text)
        for leaked in ("hunter22", "sk-abcdefgh12345678", "abcdef123456", "abcdefghijkl", "AKIAABCDEFGHIJKLMNOP",
                       "s3cret", "MIIE"):
            self.assertNotIn(leaked, out)
        self.assertIn("token = get_token()", out)                  # 代码本身不动
        self.assertIn('password = os.environ["PW"]', out)
        self.assertEqual(sum(hits.values()), 7)

    def test_redaction_reported_before_sending(self):
        self.material.write_text('DB = "postgres://bob:s3cret@db/x"\n', encoding="utf-8")
        code, out, _ = self.review()
        self.assertIn("脱敏", out)
        code, out, _ = self.review({"--provider": (0, pi_out(), "")}, go=True)
        self.assertNotIn("s3cret", self.calls[0][2])
        self.assertIn("redacted: 1", self.traces()[0].read_text(encoding="utf-8"))

    def test_peer_session_refuses_to_dispatch(self):
        argv = ["dispatch.py", "review", "--host", "codex", "--file", str(self.material), "--go"]
        with mock.patch.dict(os.environ, {"AI_CROSS_PEER": "1"}), mock.patch.object(sys, "argv", argv), self.fake({}):
            code, _, err = self.call(lambda _: dispatch.main())
        self.assertEqual(code, 2)
        self.assertEqual(self.calls, [])
        self.assertIn("不再往下派发", err)


class TestRouteTimeout(unittest.TestCase):
    AGY, PI = {"channel": "agy"}, {"channel": "pi:zai"}

    def test_agy_waits_longer_and_explicit_timeout_wins(self):
        args = argparse.Namespace(timeout=None)
        self.assertEqual(dispatch.route_timeout(args, self.AGY), 1800)
        self.assertEqual(dispatch.route_timeout(args, {"channel": "acp:agy"}), 1800)
        self.assertEqual(dispatch.route_timeout(args, self.PI), 480)
        self.assertEqual(dispatch.route_timeout(argparse.Namespace(timeout=60), self.AGY), 60)

    def test_hint_follows_the_slowest_route(self):
        args = argparse.Namespace(timeout=None)
        self.assertEqual(dispatch.wait_hint(args, [self.PI]), "命令超时设到 10 分钟")
        self.assertIn("最长等 30 分钟：放后台运行", dispatch.wait_hint(args, [self.PI, self.AGY]))


class TestRun(DBase):
    def run_task(self, outputs=None, **over):
        task = self.home / "task.txt"
        task.write_text("写一个函数 slugify(title)，带 5 个单元测试。\n", encoding="utf-8")
        args = dict(host="claude-code", task_file=str(task), file=None, read_dir=None, entry=None, tier=None,
                    thinking="low", project=str(self.project), timeout=5, json=False, go=False)
        args.update(over)
        with self.fake(outputs or {}):
            return self.call(dispatch.cmd_run, **args)

    def test_task_attaches_decided_transparently_while_plan_and_review_default_off(self):
        (self.project / ".aicross").mkdir()
        decided = self.project / ".aicross" / "decided.md"
        content = "# 已定事项\n\n- 使用独有项目约束 EXPLICIT-ONLY\n"
        decided.write_text(content, encoding="utf-8")

        # task（干活）默认附上 decided.md，且预览材料与提示明确披露；--no-decided 可跳过
        code, preview, err = self.run_task(kind="task", entry="pi-zai-coding-cn.zhipu")
        self.assertEqual(code, 0, err)
        self.assertIn(".aicross/decided.md", preview)
        self.assertIn("--no-decided", preview)
        self.calls.clear()
        code, _, err = self.run_task(
            {"--provider": (0, pi_out(model="glm-5.3-flash"), "")},
            kind="task", entry="pi-zai-coding-cn.zhipu", go=True)
        self.assertEqual(code, 0, err)
        self.assertIn("EXPLICIT-ONLY", self.calls[0][2])
        self.calls.clear()

        code, preview_no, err = self.run_task(kind="task", entry="pi-zai-coding-cn.zhipu", no_decided=True)
        self.assertEqual(code, 0, err)
        self.assertNotIn(".aicross/decided.md", preview_no)
        code, _, err = self.run_task(
            {"--provider": (0, pi_out(model="glm-5.3-flash"), "")},
            kind="task", entry="pi-zai-coding-cn.zhipu", no_decided=True, go=True)
        self.assertEqual(code, 0, err)
        self.assertNotIn("EXPLICIT-ONLY", self.calls[0][2])
        self.calls.clear()

        # plan（独立出方案）默认不附 decided.md；--with-decided 时附上并在预览披露
        code, preview_plan, err = self.run_task(kind="plan", entry="pi-zai-coding-cn.zhipu")
        self.assertEqual(code, 0, err)
        self.assertNotIn(".aicross/decided.md", preview_plan)
        code, _, err = self.run_task(
            {"--provider": (0, pi_out(model="glm-5.3"), "")},
            kind="plan", entry="pi-zai-coding-cn.zhipu", go=True)
        self.assertEqual(code, 0, err)
        self.assertNotIn("EXPLICIT-ONLY", self.calls[0][2])
        self.calls.clear()

        code, preview_plan_with, err = self.run_task(kind="plan", entry="pi-zai-coding-cn.zhipu", with_decided=True)
        self.assertEqual(code, 0, err)
        self.assertIn(".aicross/decided.md", preview_plan_with)
        code, _, err = self.run_task(
            {"--provider": (0, pi_out(model="glm-5.3"), "")},
            kind="plan", entry="pi-zai-coding-cn.zhipu", with_decided=True, go=True)
        self.assertEqual(code, 0, err)
        self.assertIn("EXPLICIT-ONLY", self.calls[0][2])
        self.assertEqual(decided.read_text(encoding="utf-8"), content)
        self.calls.clear()

    def test_agy_blind_full_isolation_uses_per_slot_acp_and_degrades_on_fallback(self):
        settings = self.home / ".gemini" / "antigravity-cli" / "settings.json"
        settings.parent.mkdir(parents=True, exist_ok=True)
        settings.write_text(json.dumps({
            "gcp": {"project": "p-9"},
            "trustedWorkspaces": ["D:/secret"],
            "customModelsConfig": [{"apiKey": "sk-never-copy"}],
        }), encoding="utf-8")
        agy = {
            "id": "agy.google", "channel": "agy", "kind": "cli", "vendor": "Google",
            "billing": "subscription", "tier": "low", "model": "gemini-4-hydrogen-low",
            "version": "1.6.4", "isolation": "full",
        }
        seen_acp = []

        def fake_prompt_once(cmd, cwd, prompt, timeout, **kwargs):
            seen_acp.append((list(cmd), cwd, kwargs))
            return {
                "answer": "独立盲审结论", "model": "gemini-4-hydrogen", "thinking": "low",
                "denied": [], "tools": 0, "usage": {"inputTokens": 42, "outputTokens": 7, "cachedReadTokens": 10},
                "log": ["acp-log"], "stop": "end_turn", "stderr": "", "error": "", "error_kind": "",
            }

        with mock.patch.object(Path, "home", return_value=self.home), \
             mock.patch.object(dispatch.acp_client, "prompt_once", fake_prompt_once):
            r = dispatch.call(agy, "材料", str(self.home), 30, "high", "p", blind=True, tools=False)
        self.assertEqual(r["status"], "ok", r["error"])
        self.assertEqual(r["isolation"], "full")
        self.assertEqual(r["identity"], "gemini-4-hydrogen")
        cmd = seen_acp[0][0]
        self.assertIn("--gemini-dir", cmd)
        self.assertIn("--include-default-customizations=false", cmd)
        gdir = Path(cmd[cmd.index("--gemini-dir") + 1])
        copied = json.loads((gdir / "antigravity-cli" / "aicross-readonly" / "settings.json").read_text(encoding="utf-8"))
        self.assertEqual(copied["toolPermission"], "strict")
        self.assertEqual(copied["gcp"], {"project": "p-9"})
        self.assertNotIn("trustedWorkspaces", copied)
        self.assertNotIn("customModelsConfig", copied)

        # ACP 启动失败回退一次性 CLI 时，isolation 降级记为 partial
        done = jl({"event": "result", "result": {"status": "SUCCESS", "response": "回退结论", "usage": {"input_tokens": 9, "output_tokens": 2}}})
        with mock.patch.object(Path, "home", return_value=self.home), \
             mock.patch.object(dispatch.acp_client, "prompt_once", return_value={
                 "answer": "", "model": "", "thinking": None, "denied": [], "tools": 0,
                 "usage": {}, "log": [], "stop": "", "stderr": "", "error": "acp unavailable", "error_kind": "error",
             }), \
             self.fake({"": (0, done, "")}):
            r_fb = dispatch.call(agy, "材料", str(self.home), 30, "high", "p", blind=True, tools=False)
        self.assertEqual(r_fb["status"], "ok")
        self.assertEqual(r_fb["isolation"], "partial")

    def test_named_model_is_sent_and_manifest_is_unchanged(self):
        before = inventory.manifest_path().read_bytes()
        with mock.patch.object(Path, "home", return_value=self.home):
            code, out, err = self.run_task({"exec": (0, CODEX_OUT, "")}, entry="codex.openai",
                                           model="custom-model", thinking="xhigh", go=True)
        self.assertEqual(code, 0, err)
        cmd = self.calls[0][0]
        self.assertEqual(cmd[cmd.index("-m") + 1], "custom-model")
        self.assertIn('model_reasoning_effort="xhigh"', cmd)
        self.assertEqual(inventory.manifest_path().read_bytes(), before)
        self.assertIn("custom-model", self.traces()[0].read_text(encoding="utf-8"))
        with mock.patch.object(Path, "home", return_value=self.home):
            code, out, err = self.run_task(entry="codex.openai", model="custom-model", thinking="xhigh")
        self.assertEqual(code, 0, err)
        self.assertIn("点名模型", out)
        self.assertIn("超高", out)

    def test_needs_an_executor(self):
        code, _, err = self.run_task(go=True)
        self.assertEqual((code, self.calls), (1, []))
        self.assertIn("set --executor", err)

    def test_plan_then_go_sends_task_verbatim(self):
        self.setm(executor="pi-zai-coding-cn.zhipu:low")
        code, out, _ = self.run_task()
        self.assertEqual((code, self.calls), (0, []))              # 不带 --go 不发送
        self.assertIn("[ai-cross] 执行 → Zhipu glm-5.3-flash（经 pi）", out)
        code, out, _ = self.run_task({"--provider": (0, pi_out("def slugify(title): ...", model="glm-5.3-flash"), "")},
                                     go=True, file=[str(self.material)])
        self.assertEqual(code, 0)
        cmd, cwd, stdin = self.calls[0]
        self.assertTrue(stdin.startswith("写一个函数 slugify(title)"))    # 任务原文，不套审查模板
        self.assertNotIn("请独立审查", stdin)
        # 参考材料附在任务后面；不在项目目录下，标题用绝对路径
        self.assertIn(f"===== 文件：{self.material.resolve()} =====", stdin)
        self.assertNotIn("--no-context-files", cmd)                 # 执行者不做盲审隔离
        self.assertIn("--no-tools", cmd)                            # 但同样没有工具，落盘归宿主
        self.assertEqual(cmd[cmd.index("--thinking") + 1], "low")
        self.assertIn("def slugify", out)
        self.assertIn("--author Zhipu", out)                        # 提示后续交叉验证要回避的厂商
        trace = self.traces()[0].read_text(encoding="utf-8")
        for needle in ('role: "执行"', 'visibility: "共享"', 'isolation: "部分"', "写一个函数 slugify"):
            self.assertIn(needle, trace)

    def test_kind_plan_picks_other_vendor_and_appends_plan_format(self):
        # 宿主是 Claude Code，没设默认执行者也能出方案：按审查者的规则避开 Anthropic
        code, out, err = self.run_task(kind="plan")
        self.assertEqual((code, self.calls), (0, []), err)
        self.assertIn("[ai-cross] 出方案 →", out)
        self.assertNotIn("Anthropic", out.split("\n")[2])
        code, out, err = self.run_task({"exec": (0, CODEX_OUT, ""), "--provider": (0, pi_out("## 结论\n可行"), ""),
                                        "agy": (0, "", "")}, kind="plan", go=True)
        stdin = self.calls[0][2]
        self.assertTrue(stdin.startswith("写一个函数 slugify(title)"))
        self.assertIn("这一轮只出方案", stdin)
        self.assertIn("## 要用户拍板", stdin)
        self.assertIn("- 对照：", out)
        self.assertNotIn("照这个格式", out)
        self.assertNotIn("<它的方案", out)
        self.assertIn("- 出方案：", out)

    def test_named_executor_and_claude_not_restricted(self):
        code, out, _ = self.run_task({"claude": (0, CLAUDE_OUT, "")}, entry="claude.anthropic", go=True)
        self.assertEqual(code, 0)
        cmd = self.calls[0][0]
        self.assertNotIn("--restricted", cmd)
        self.assertIn("--no-session-persistence", cmd)
        self.assertEqual(cmd[cmd.index("--settings") + 1], '{"autoMemoryEnabled":false}')
        self.assertIn("同厂商", out)                                # 宿主就是 Claude 时提醒可用内部通道

    def test_read_dir_runs_in_project_with_read_only_tools(self):
        code, out, _ = self.run_task(entry="codex.openai:high", read_dir=str(self.project), project=None)
        self.assertEqual((code, self.calls), (0, []))
        self.assertIn("gpt-6.1-sol", out)                           # 「条目:档位」的写法也认
        self.assertIn("只读运行", out)
        self.assertIn(str(self.project / ".aicross" / "runs"), out)         # 没给 --project 时留痕跟着只读目录走
        self.run_task({"exec": (0, CODEX_OUT, "")}, entry="codex.openai", read_dir=str(self.project), go=True)
        cmd, cwd, _ = self.calls[0]
        self.assertEqual(Path(cwd), self.project.resolve())         # 在项目目录里跑
        self.assertEqual(cmd[cmd.index("-s") + 1], "read-only")     # 沙箱只读
        self.assertTrue((self.project / "AGENTS.md").exists())      # 跑完不清理用户的目录
        self.calls.clear()
        self.run_task({"--provider": (0, pi_out(model="glm-5.3-flash"), "")}, entry="pi-zai-coding-cn.zhipu",
                      read_dir=str(self.project), go=True)
        cmd = self.calls[0][0]
        self.assertEqual(cmd[cmd.index("--tools") + 1], "read,grep,find,ls")
        self.assertNotIn("--no-tools", cmd)
        self.calls.clear()
        self.run_task({"claude": (0, CLAUDE_OUT, "")}, entry="claude.anthropic", read_dir=str(self.project), go=True)
        cmd = self.calls[0][0]
        self.assertEqual(cmd[cmd.index("--tools") + 1], "Read,Grep,Glob")

    def test_read_dir_refuses_channels_without_read_only_mode(self):
        for channel in ("kimi", "agy"):
            pick = {"id": channel, "channel": channel, "kind": "cli", "vendor": "X", "billing": "subscription",
                    "tier": "low", "model": "m"}
            with self.fake({}):
                r = dispatch.call(pick, "任务", str(self.project), 5, "low", "p", blind=False, tools=True)
            self.assertEqual((r["status"], self.calls), ("skipped", []), channel)
        self.assertEqual(self.run_task(entry="codex.openai", read_dir=str(self.home / "nope"))[0], 2)

    def test_review_plan_points_to_run_for_work(self):
        _, out, _ = self.review()
        self.assertIn("dispatch.py run", out)


class TestSmoke(DBase):
    def test_smoke_records_pass_and_fail(self):
        outputs = {"glm-5.3-flash": (0, pi_out("收到", model="glm-5.3-flash"), ""),
                   "glm-5.3": (0, pi_out("收到"), ""), "exec": (1, "", "401 Unauthorized")}
        with self.fake(outputs):
            code, out, _ = self.call(dispatch.cmd_smoke, entry=["pi-zai-coding-cn.zhipu", "codex.openai"],
                                     all=False, timeout=5)
        self.assertEqual(code, 1)
        smoke = {e["id"]: e["smoke"] for e in self.manifest()["entries"]}
        self.assertEqual(smoke["pi-zai-coding-cn.zhipu"]["status"], "ok")
        self.assertEqual(smoke["codex.openai"]["status"], "fail")
        self.assertIn("401", smoke["codex.openai"]["reason"])
        tested = sorted(c[0][c[0].index("--model") + 1] for c in self.calls if "--provider" in c[0])
        self.assertEqual(tested, ["glm-5.3", "glm-5.3-flash"])     # 每个档位的模型都测
        _, res = self.pick("workbuddy", n=3)                       # 冒烟失败的 codex 之后不再被选中
        self.assertNotIn("codex.openai", [p["id"] for p in res["picked"]])

    def test_smoke_fails_entry_when_one_tier_is_dead(self):
        outputs = {"glm-5.3-flash": (0, pi_out("收到", model="glm-5.3-flash"), ""),
                   "glm-5.3": (0, pi_out(stop="error"), "")}
        with self.fake(outputs):
            code, out, _ = self.call(dispatch.cmd_smoke, entry=["pi-zai-coding-cn.zhipu"], all=False, timeout=5)
        self.assertEqual(code, 1)
        smoke = next(e["smoke"] for e in self.manifest()["entries"] if e["id"] == "pi-zai-coding-cn.zhipu")
        self.assertEqual(smoke["status"], "fail")
        self.assertIn("glm-5.3：", smoke["reason"])                # 原因里点名是哪一档哪个模型
        self.assertIn("重新 save", out)

    def test_smoke_cc_switch_hint_includes_entry_models_and_path(self):
        with self.fake({"exec": (0, "收到", "")}):
            code, out, _ = self.call(dispatch.cmd_smoke, entry=["cc-switch-deepseek.deepseek"], all=False, timeout=5)
        self.assertEqual(code, 0)
        self.assertIn('verify_model.py --provider "DeepSeek" --models "deepseek-v4-flash"', out)


class TestProjectFolder(DBase):
    def test_review_only_sends_explicit_materials(self):
        (self.project / ".aicross").mkdir()
        decided = self.project / ".aicross" / "decided.md"
        content = "# 已定事项\n\n- 2026-11-02 不处理 IE（只用 Chrome）\n"
        decided.write_text(content, encoding="utf-8")
        code, _, err = self.review({"--provider": (0, pi_out(), "")}, go=True)
        self.assertEqual(code, 0, err)
        self.assertNotIn("不处理 IE", self.calls[0][2])
        self.assertNotIn("不处理 IE", self.traces()[0].read_text(encoding="utf-8"))
        self.assertEqual(decided.read_text(encoding="utf-8"), content)

    def test_explicit_decided_file_is_listed_and_redacted(self):
        (self.project / ".aicross").mkdir()
        decided = self.project / ".aicross" / "decided.md"
        decided.write_text(
            '# 已定事项\n\n- 不轮换 password = "hunter2hunter2"\n', encoding="utf-8")
        files = [str(self.material), str(decided)]
        code, preview, err = self.review(file=files)
        self.assertEqual(code, 0, err)
        self.assertIn(".aicross/decided.md", preview)
        self.assertEqual(self.calls, [])
        code, _, err = self.review({"--provider": (0, pi_out(), "")}, file=files, go=True)
        self.assertEqual(code, 0, err)
        prompt = self.calls[0][2]
        self.assertIn("===== 文件：.aicross/decided.md =====", prompt)
        self.assertIn("不轮换 password", prompt)
        self.assertNotIn("hunter2hunter2", prompt)
        self.assertNotIn("hunter2hunter2", self.traces()[0].read_text(encoding="utf-8"))

    def test_reviewer_count_below_one_is_refused(self):
        with self.assertRaises(SystemExit):
            inventory.choose_reviewers(self.manifest(), "claude-code", n=-1)

    def test_two_commands_in_one_second_get_separate_folders(self):
        first, second = dispatch.claim_run(self.project), dispatch.claim_run(self.project)
        if first[:15] == second[:15]:                              # 跨秒时两个名字本来就不同
            self.assertEqual(second, first + "-2")
        self.assertNotEqual(first, second)
        self.assertTrue((self.project / ".aicross" / "runs" / second).is_dir())

    def test_empty_entry_name_is_refused(self):
        channels = {"pi:xai": {"kind": "pi", "source": "x", "models": [{"id": "grok-4.6", "vendor": "xAI"}]}}
        with self.assertRaises(SystemExit):
            inventory.build_entry({"channel": "pi:xai", "id": "审查", "tiers": {"low": "grok-4.6"}}, channels)

    def test_redirected_claude_needs_an_explicit_vendor(self):
        channels = {"claude": {"kind": "cli", "source": "x", "redirected": True,
                               "models": [{"id": "sonnet", "vendor": "Anthropic"}]}}
        item = {"channel": "claude", "tiers": {"mid": "sonnet"}}
        with self.assertRaises(SystemExit):
            inventory.build_entry(item, channels)
        self.assertEqual(inventory.build_entry(dict(item, vendor="Zhipu"), channels)["vendor"], "Zhipu")

    def test_update_manifest_rereads_before_writing(self):
        stale = inventory.load_manifest()
        inventory.update_manifest(lambda d: d["notes"].append("甲"))
        inventory.update_manifest(lambda d: d["notes"].append("乙"))
        self.assertEqual(self.manifest()["notes"][-2:], ["甲", "乙"])
        self.assertNotIn("甲", stale["notes"])

    def test_files_changed_during_a_dispatch_are_listed(self):
        import subprocess
        if subprocess.run(["git", "init", "-q", str(self.project)], capture_output=True).returncode != 0:
            self.skipTest("没有 git")
        (self.project / "a.txt").write_text("a", encoding="utf-8")
        before = dispatch.project_state(self.project)
        self.assertEqual(dispatch.changed_files(before, self.project), [])
        (self.project / "b.txt").write_text("b", encoding="utf-8")
        (self.project / ".aicross").mkdir(exist_ok=True)
        (self.project / ".aicross" / "x.md").write_text("x", encoding="utf-8")
        self.assertEqual(dispatch.changed_files(before, self.project), ["b.txt"])

    def test_legacy_dispatch_folder_is_migrated(self):
        legacy = self.project / ".dispatch"
        (legacy / "run-a" / "n.before").mkdir(parents=True)
        (legacy / "run-a" / "n.before" / "x.txt").write_text("old", encoding="utf-8")
        (legacy / ".gitignore").write_text("*\n", encoding="utf-8")
        (legacy / "20260913-191317-pi-m-验证.md").write_text(
            '---\nrun_id: "run-a"\nbefore_dir: ".dispatch/run-a/n.before"\n---\n', encoding="utf-8")
        (legacy / "notes.txt").write_text("x", encoding="utf-8")
        dispatch.migrate_legacy(self.project)
        self.assertFalse(legacy.exists())
        folder = self.project / ".aicross" / "runs" / "20260913-191317-runa"
        record = (folder / "20260913-191317-pi-m-验证.md").read_text(encoding="utf-8")
        self.assertIn(".aicross/runs/20260913-191317-runa/.snapshots/n.before", record)
        self.assertEqual((folder / ".snapshots" / "n.before" / "x.txt").read_text(encoding="utf-8"), "old")
        self.assertTrue((self.project / ".aicross" / "runs" / "旧记录" / "notes.txt").is_file())

    def test_independence_label(self):
        full = {"isolation": "full", "vendor": "Google"}
        self.assertEqual(dispatch.independence(full, "OpenAI"), "独立")
        self.assertEqual(dispatch.independence({"isolation": "dir", "vendor": "OpenAI"}, "OpenAI"),
                         "非独立：隔离不完整、同一家厂商")
        self.assertEqual(dispatch.independence(full, None), "非独立：被审方厂商未知")
        self.assertEqual(dispatch.independence(full, None, no_author=True), "独立")


class TestStartAndVerdict(DBase):
    def start(self, host="claude-code", engine=(None, None)):
        with mock.patch.object(dispatch, "engine_config", return_value=engine):
            return self.call(dispatch.cmd_start, host=host)

    def test_start_with_manifest_lists_entries_and_next_commands(self):
        code, out, _ = self.start()
        self.assertEqual(code, 0)
        self.assertIn("默认审查顺序", out)
        self.assertIn("dispatch.py review --host claude-code", out)
        self.assertIn("--text-file <任务文本>", out)

    def test_start_without_manifest_exits_3_and_points_to_setup(self):
        inventory.manifest_path().unlink()
        code, out, _ = self.start()
        self.assertEqual(code, 3)
        self.assertIn("setup.md", out)

    def test_start_as_dispatched_peer_says_answer_directly(self):
        with mock.patch.dict(os.environ, {"AI_CROSS_PEER": "1"}):
            code, out, _ = self.start()
        self.assertEqual(code, 0)
        self.assertIn("不派发", out)
        self.assertNotIn("默认审查顺序", out)

    def test_start_prefers_engine_config_and_reports_engine_problems(self):
        config = {"defaultMode": "builtin-blind", "modes": [
            {"id": "builtin-blind", "name": "盲审模式", "default": True, "stages": [[
                {"role": "验证", "effective": {"agent": "pi", "provider": "opencode-go", "model": "glm-5.3", "state": "可用"}},
                {"role": "验证", "unfilledReason": "未选人"}]]},
            {"id": "builtin-arena", "name": "擂台模式", "stages": [[
                {"role": "执行", "effective": None, "unfilledReason": None}]]},
            {"id": "builtin-swarm", "name": "蜂群模式", "stages": []}]}
        code, out, _ = self.start(engine=(config, None))
        self.assertEqual(code, 0)
        self.assertIn("盲审模式（默认）：验证 pi/opencode-go/glm-5.3，可用；验证 没有人选（未选人）", out)
        self.assertNotIn("擂台模式", out)                           # 全是未设空位的非默认模式不列
        self.assertNotIn("蜂群模式", out)                           # 没有位置的非默认模式不列
        self.assertNotIn("默认审查顺序", out)                        # 走引擎就不看 manifest
        code, out, _ = self.start(engine=(None, "主 agent claude 没有配置"))
        self.assertIn("主 agent claude 没有配置", out)
        self.assertIn("默认审查顺序", out)                          # 引擎用不了，改按 manifest

    def test_start_marks_review_mode_from_engine(self):
        seat = {"role": "验证", "effective": {"agent": "pi", "provider": "zai", "model": "glm-5.3", "state": "可用"}}
        config = {"defaultMode": "builtin-economy", "reviewMode": "builtin-jury", "modes": [
            {"id": "builtin-economy", "name": "经济模式", "default": True, "stages": [[dict(seat, role="执行")]]},
            {"id": "builtin-jury", "name": "评审模式", "stages": [[seat]]},
            {"id": "builtin-blind", "name": "盲审模式", "stages": [[seat]]}]}
        code, out, _ = self.start(engine=(config, None))
        self.assertEqual(code, 0)
        self.assertIn("经济模式（默认）：", out)
        self.assertIn("评审模式（审用）：", out)
        self.assertIn("盲审模式：", out)
        same = dict(config, reviewMode="builtin-economy")
        _, out, _ = self.start(engine=(same, None))
        self.assertIn("经济模式（默认，审用）：", out)

    def test_engine_config_is_none_without_aicross_or_for_unknown_hosts(self):
        with mock.patch.object(dispatch, "find_aicross_exe", return_value=None):
            self.assertEqual(dispatch.engine_config("claude-code"), (None, None))
        with mock.patch.object(dispatch.shutil, "which", return_value="/x/aicross"):
            done = mock.Mock(returncode=1, stdout="", stderr="主 agent 未配置\n更多")
            with mock.patch.object(dispatch.subprocess, "run", return_value=done) as run:
                self.assertEqual(dispatch.engine_config("claude-code"), (None, "主 agent 未配置"))
                self.assertEqual(run.call_args[0][0][1:], ["config", "show", "--host", "claude"])
                dispatch.engine_config("Qoder")                    # 不在别名表里的宿主名原样交给引擎
                self.assertEqual(run.call_args[0][0][1:], ["config", "show", "--host", "qoder"])
            empty_cfg = json.dumps({"defaultMode": "builtin-economy", "modes": [
                {"id": "builtin-economy", "name": "经济模式", "stages": [[{"role": "执行", "effective": None}]]}]})
            empty_done = mock.Mock(returncode=0, stdout=empty_cfg, stderr="")
            with mock.patch.object(dispatch.subprocess, "run", return_value=empty_done):
                self.assertEqual(dispatch.engine_config("codex"), (None, "宿主 codex 还没有配人选"))

    def test_mode_has_seat_ignores_unfilled_reason_without_effective(self):
        unfilled_only_mode = {
            "id": "builtin-arena",
            "name": "擂台模式",
            "stages": [[{"role": "执行", "effective": None, "unfilledReason": "角色默认 不合规，未采用"}]],
        }
        self.assertFalse(dispatch._mode_has_seat(unfilled_only_mode))

        cfg = {"defaultMode": "builtin-blind", "modes": [
            {"id": "builtin-blind", "name": "盲审模式", "default": True, "stages": [[
                {"role": "验证", "effective": {"agent": "pi", "provider": "opencode-go", "model": "glm-5.3", "state": "可用"}},
                {"role": "验证", "unfilledReason": "未选人"},
            ]]},
            unfilled_only_mode,
        ]}
        code, out, _ = self.start(engine=(cfg, None))
        self.assertEqual(code, 0)
        self.assertNotIn("擂台模式", out)
        self.assertIn("验证 没有人选（未选人）", out)

        with mock.patch.object(dispatch.shutil, "which", return_value="/x/aicross"):
            only_unfilled = json.dumps({"defaultMode": "builtin-arena", "modes": [unfilled_only_mode]})
            done = mock.Mock(returncode=0, stdout=only_unfilled, stderr="")
            with mock.patch.object(dispatch.subprocess, "run", return_value=done):
                self.assertEqual(dispatch.engine_config("codex"), (None, "宿主 codex 还没有配人选"))

    def test_verdict_goes_into_the_latest_run_dir(self):
        self.review({"--provider": (0, pi_out(), "")}, go=True)
        table = self.home / "verdict.md"
        table.write_text("| 结论 | 选择 | 理由 | 写入已定事项 |\n|---|---|---|---|\n| 空列表除零 | 改 | 会崩 | 否 |\n"
                         "| 命名 | 以后不再报 | 风格 | 是 |\n", encoding="utf-8")
        code, out, _ = self.call(dispatch.cmd_verdict, verdict_file=str(table), project=str(self.project), run=None)
        self.assertEqual(code, 0)
        self.assertIn("改 1 件，不改 0 件，以后不再报 1 件", out)
        saved = self.traces()[0].parent / "裁决.md"
        self.assertIn("空列表除零", saved.read_text(encoding="utf-8"))

    def test_verdict_picks_numeric_suffix_latest_run_dir(self):
        runs = self.project / ".aicross" / "runs"
        for name in ("20261115-201451", "20261115-201451-2", "20261115-201451-10"):
            (runs / name).mkdir(parents=True, exist_ok=True)
        table = self.home / "verdict.md"
        table.write_text("| 结论 | 选择 | 理由 | 写入已定事项 |\n|---|---|---|---|\n| 测试 | 改 | 验证 | 否 |\n",
                         encoding="utf-8")
        code, out, _ = self.call(dispatch.cmd_verdict, verdict_file=str(table), project=str(self.project), run=None)
        self.assertEqual(code, 0)
        self.assertIn("20261115-201451-10", out)
        self.assertTrue((runs / "20261115-201451-10" / "裁决.md").is_file())
        self.assertFalse((runs / "20261115-201451-2" / "裁决.md").exists())

    def test_verdict_rejects_tables_without_choices_and_missing_runs(self):
        table = self.home / "verdict.md"
        table.write_text("| 结论 | 选择 |\n|---|---|\n| 空列表除零 | 待定 |\n", encoding="utf-8")
        code, _, err = self.call(dispatch.cmd_verdict, verdict_file=str(table), project=str(self.project), run=None)
        self.assertEqual(code, 2)
        self.assertIn("没有认出", err)
        table.write_text("| 空列表除零 | 改 |\n", encoding="utf-8")
        code, _, err = self.call(dispatch.cmd_verdict, verdict_file=str(table), project=str(self.project), run=None)
        self.assertEqual(code, 1)
        self.assertIn("找不到派发目录", err)


if __name__ == "__main__":
    unittest.main()


class TestMacAndModelCompatibility(DBase):
    def test_write_utf8_preserves_line_endings(self):
        path = self.home / "utf8.txt"
        dispatch.write_utf8(path, "中文\r\nLF\n")
        self.assertEqual(path.read_bytes(), "中文\r\nLF\n".encode("utf-8"))

    def test_engine_search_order_and_executable_requirement(self):
        local = self.home / ".local" / "bin" / "aicross"
        app = self.home / "Applications" / "aicross.app" / "Contents" / "MacOS" / "aicross"
        for path in (local, app):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()
        executable = {app}
        with mock.patch.object(dispatch.sys, "platform", "darwin"), \
             mock.patch.dict(os.environ, {"HOME": str(self.home), "USERPROFILE": str(self.home)}), \
             mock.patch.object(dispatch.shutil, "which", return_value=None), \
             mock.patch.object(Path, "is_file", lambda path: path in (local, app)), \
             mock.patch.object(dispatch.os, "access", lambda path, mode: mode == os.X_OK and Path(path) in executable):
            self.assertEqual(dispatch.find_aicross_exe(), str(app))
            executable.add(local)
            self.assertEqual(dispatch.find_aicross_exe(), str(local))
            with mock.patch.object(dispatch.shutil, "which", return_value="/path/aicross"):
                self.assertEqual(dispatch.find_aicross_exe(), "/path/aicross")
            with mock.patch.object(dispatch.sys, "platform", "linux"):
                self.assertIsNone(dispatch.find_aicross_exe())

    def test_start_prints_quoted_full_path_and_host_aliases(self):
        config = {"modes": [{"stages": [[{"effective": {"agent": "codex", "model": "m"}}]]}]}
        with mock.patch.object(dispatch, "engine_config", return_value=(config, None)), \
             mock.patch.object(dispatch, "find_aicross_exe", return_value="/Applications/My App/aicross"), \
             mock.patch.object(dispatch.shutil, "which", return_value=None):
            code, out, _ = self.call(dispatch.cmd_start, host="antigravity")
        self.assertEqual(code, 0)
        self.assertIn("'/Applications/My App/aicross'", out)
        self.assertEqual(dispatch.engine_host("antigravity"), "agy")
        self.assertEqual(dispatch.engine_host("gemini-cli"), "gemini")

    def test_codex_model_cache_validates_slug_without_mutating_pick(self):
        pick = {"channel": "codex", "model": "original"}
        with mock.patch.object(Path, "home", return_value=self.home):
            self.assertEqual(dispatch.override_model([pick], "custom")[0]["model"], "custom")
            cache = self.home / ".codex/models_cache.json"
            cache.parent.mkdir()
            cache.write_text(json.dumps({"models": [{"slug": "allowed"}]}), encoding="utf-8")
            self.assertEqual(dispatch.override_model([pick], "allowed")[0]["model"], "allowed")
            with self.assertRaises(SystemExit):
                dispatch.override_model([pick], "unknown")
        self.assertEqual(pick["model"], "original")

    def test_pi_xhigh_checks_supported_levels_and_other_channels_use_high(self):
        pick = {"id": "pi.test", "channel": "pi:test", "model": "custom"}
        with mock.patch.object(dispatch, "pi_supported_thinking", return_value=["low", "high"]):
            result = dispatch.call_pi(pick, "task", str(self.home), 5, "xhigh")
        self.assertIn("不支持 xhigh", result["error"])
        with mock.patch.object(dispatch, "pi_supported_thinking", return_value=["xhigh"]), \
             mock.patch.object(dispatch, "run_process", return_value=(0, pi_out(model="custom"), "", None)) as run:
            dispatch.call_pi(pick, "task", str(self.home), 5, "xhigh")
        cmd = run.call_args[0][0]
        self.assertEqual(cmd[cmd.index("--thinking") + 1], "xhigh")
        with mock.patch.object(dispatch, "call_claude", return_value=dispatch.base_result()) as run, \
             mock.patch.object(dispatch, "record_usage"):
            dispatch.call({"channel": "claude", "model": "m"}, "task", str(self.home), 5, "xhigh", "p")
        self.assertEqual(run.call_args[0][4], "high")

    def test_task106_strict_blind_rejects_same_or_unknown_or_duplicate_vendor_entry(self):
        # 1) 点名与宿主同厂商（host=claude-code -> Anthropic）默认拒绝，零启动
        code, _, err = self.review(entry=["claude.anthropic"], go=True)
        self.assertEqual(code, 1)
        self.assertIn("同厂商", err)
        self.assertEqual(self.calls, [])

        # 2) 显式 --allow-non-independent 时允许按非独立复核运行
        code, _, err = self.review(
            {"claude": (0, json.dumps({"is_error": False, "result": "复核通过", "usage": {}}), "")},
            entry=["claude.anthropic"],
            allow_non_independent=True,
            go=True,
        )
        self.assertEqual(code, 0, err)
        self.assertEqual(len(self.calls), 1)

        # 3) 点名未知厂商条目默认拒绝
        data = inventory.load_manifest()
        data["entries"].append({
            "id": "acp-unknown.other", "channel": "acp:other", "vendor": "未知",
            "billing": "subscription", "billing_source": "other", "isolation": "partial",
            "tiers": {"high": "m-x"}, "smoke": {"status": "ok", "date": "2026-12-29"},
        })
        inventory.write_manifest(data)
        self.calls.clear()
        code, _, err = self.review(entry=["acp-unknown.other"], go=True)
        self.assertEqual(code, 1)
        self.assertIn("未知厂商", err)
        self.assertEqual(self.calls, [])

        # 4) 多路点名落在同一厂商默认拒绝
        data["entries"].append({
            "id": "pi-second.zhipu", "channel": "pi:zai-coding-cn", "vendor": "Zhipu",
            "billing": "subscription", "billing_source": "zai", "isolation": "full",
            "tiers": {"high": "glm-5.3"}, "smoke": {"status": "ok", "date": "2026-12-29"},
        })
        inventory.write_manifest(data)
        self.calls.clear()
        code, _, err = self.review(entry=["pi-zai-coding-cn.zhipu", "pi-second.zhipu"], go=True)
        self.assertEqual(code, 1)
        self.assertIn("同一厂商", err)
        self.assertEqual(self.calls, [])
