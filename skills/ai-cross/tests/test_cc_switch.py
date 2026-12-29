# cc_switch.py 单元测试。纯标准库,mock 掉 claude CLI 与真实 cc-switch 库,不发任何网络请求。
# 跑法: python -m unittest discover -s tests  (在 dist/ai-cross 目录下)
import io
import json
import os
import sqlite3
import sys
import tempfile
import unittest
from argparse import Namespace
from contextlib import redirect_stdout, redirect_stderr
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "references"))
import cc_switch

TOKEN = "sk-SECRET-NEVER-PRINT"


def make_db(path, providers, endpoints=None, with_meta=True, ep_with_app_type=True):
    if os.path.exists(path):
        os.unlink(path)
    con = sqlite3.connect(path)
    try:
        if with_meta:
            con.execute("CREATE TABLE providers (id TEXT, app_type TEXT, name TEXT, category TEXT, settings_config TEXT, meta TEXT)")
        else:
            con.execute("CREATE TABLE providers (id TEXT, app_type TEXT, name TEXT, category TEXT, settings_config TEXT)")
        if ep_with_app_type:
            con.execute("CREATE TABLE provider_endpoints (provider_id TEXT, app_type TEXT, url TEXT)")
        else:
            con.execute("CREATE TABLE provider_endpoints (provider_id TEXT, url TEXT)")
        for p in providers:
            if with_meta:
                meta = json.dumps(p["meta"]) if isinstance(p.get("meta"), dict) else p.get("meta")
                con.execute("INSERT INTO providers VALUES (?,?,?,?,?,?)",
                            (p["id"], p["app_type"], p["name"], p.get("category", ""), json.dumps(p["cfg"]), meta))
            else:
                con.execute("INSERT INTO providers VALUES (?,?,?,?,?)",
                            (p["id"], p["app_type"], p["name"], p.get("category", ""), json.dumps(p["cfg"])))
        for ep in (endpoints or []):
            if ep_with_app_type:
                con.execute("INSERT INTO provider_endpoints VALUES (?,?,?)", ep)
            else:
                con.execute("INSERT INTO provider_endpoints VALUES (?,?)", (ep[0], ep[2]))
        con.commit()
    finally:
        con.close()


GLM = {
    "id": "p1", "app_type": "claude", "name": "Zhipu GLM",
    "cfg": {"env": {
        "ANTHROPIC_BASE_URL": "https://example.invalid/api/anthropic",
        "ANTHROPIC_AUTH_TOKEN": TOKEN,
        "ANTHROPIC_DEFAULT_HAIKU_MODEL": "glm-5-turbo",
        "ANTHROPIC_DEFAULT_SONNET_MODEL": "glm-5.2",
    }},
}
NO_KEY = {"id": "p2", "app_type": "claude", "name": "NoKey", "cfg": {"env": {"ANTHROPIC_BASE_URL": "https://x.invalid"}}}
CODEX = {"id": "p3", "app_type": "codex", "name": "Codex Official", "cfg": {"env": {}}}


class Base(unittest.TestCase):
    def setUp(self):
        fd, self.db = tempfile.mkstemp(suffix=".db")
        os.close(fd)
        make_db(self.db, [GLM, NO_KEY, CODEX])
        self._old_db = cc_switch.DB
        cc_switch.DB = self.db

    def tearDown(self):
        cc_switch.DB = self._old_db
        os.unlink(self.db)

    def run_exec(self, run_mock=None, **over):
        """跑 cmd_exec,返回 (exit_code, stdout, stderr, subprocess.run 的调用参数)。"""
        args = Namespace(provider="Zhipu GLM", tier="haiku", model=None, task="任务",
                         task_file=None, tools="Read,Grep,Glob", usage=False, timeout=5)
        for k, v in over.items():
            setattr(args, k, v)
        ok = json.dumps({"is_error": False, "result": "答案", "usage": {}, "num_turns": 1, "duration_ms": 1})
        if run_mock is None:
            run_mock = mock.Mock(return_value=mock.Mock(stdout=ok, stderr="", returncode=0))
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(cc_switch.shutil, "which", return_value="claude"), \
             mock.patch.object(cc_switch.subprocess, "run", run_mock), \
             redirect_stdout(out), redirect_stderr(err):
            with self.assertRaises(SystemExit) as cm:
                cc_switch.cmd_exec(args)
        call = run_mock.call_args if run_mock.called else None
        return cm.exception.code or 0, out.getvalue(), err.getvalue(), call


class TestList(Base):
    def test_list_never_leaks_token(self):
        out = io.StringIO()
        with redirect_stdout(out):
            cc_switch.cmd_list(Namespace(human=False))
        text = out.getvalue()
        self.assertNotIn(TOKEN, text)
        provs = {p["name"]: p for p in json.loads(text)}
        self.assertTrue(provs["Zhipu GLM"]["has_token"])
        self.assertFalse(provs["NoKey"]["has_token"])
        self.assertEqual(provs["Zhipu GLM"]["tier_models"]["sonnet"], "glm-5.2")

    def test_missing_db_exits_2(self):
        cc_switch.DB = self.db + ".nope"
        out = io.StringIO()
        with redirect_stdout(out), self.assertRaises(SystemExit) as cm:
            cc_switch.cmd_list(Namespace(human=False))
        self.assertEqual(cm.exception.code, 2)


class TestExec(Base):
    def test_env_injection_and_cmd_shape(self):
        code, out, err, call = self.run_exec()
        self.assertEqual(code, 0)
        self.assertEqual(out, "答案")  # stdout 只含模型回答
        env = call.kwargs["env"]
        self.assertEqual(env["ANTHROPIC_BASE_URL"], "https://example.invalid/api/anthropic")
        self.assertEqual(env["ANTHROPIC_AUTH_TOKEN"], TOKEN)
        self.assertEqual(env["AI_CROSS_PEER"], "1")          # 防套娃标记
        self.assertNotIn("ANTHROPIC_API_KEY", env)
        cmd = call.args[0]
        self.assertIn("--output-format", cmd)                 # 唯一能查 is_error 的形式
        self.assertIn("json", cmd)
        self.assertIn("--no-session-persistence", cmd)
        self.assertEqual(cmd[cmd.index("--settings") + 1], '{"autoMemoryEnabled":false}')
        self.assertIn("--tools", cmd)
        self.assertEqual(cmd[cmd.index("--model") + 1], "glm-5-turbo")  # haiku 档映射
        self.assertEqual(call.kwargs["input"], "任务")        # task 走 stdin 不进 argv
        self.assertNotIn(TOKEN, " ".join(cmd))                # key 不进命令行

    def test_api_error_masquerade_exits_8(self):
        bad = json.dumps({"is_error": True, "api_error_status": 529, "result": "API Error: overloaded"})
        rm = mock.Mock(return_value=mock.Mock(stdout=bad, stderr="", returncode=0))
        code, out, err, _ = self.run_exec(run_mock=rm)
        self.assertEqual(code, 8)
        self.assertEqual(out, "")                             # 错误绝不伪装成答案进 stdout
        self.assertIn("API 错误", err)
        self.assertNotIn(TOKEN, out + err)

    def test_error_paths(self):
        for over, expect in ((dict(provider="不存在"), 2),
                             (dict(provider="Codex Official"), 3),
                             (dict(provider="NoKey"), 4),
                             (dict(tier="opus"), 5),          # GLM 未配 opus 档
                             (dict(task="  "), 7)):
            code, out, err, _ = self.run_exec(**over)
            self.assertEqual(code, expect, f"{over} 应 exit {expect},实得 {code}")
            self.assertNotIn(TOKEN, out + err)

    def test_explicit_model_overrides_tier(self):
        code, _, _, call = self.run_exec(model="glm-5.2[1m]")
        self.assertEqual(code, 0)
        cmd = call.args[0]
        self.assertEqual(cmd[cmd.index("--model") + 1], "glm-5.2[1m]")


class TestTask106CompatAndSecurity(Base):
    def test_cross_app_same_name_and_endpoint_isolation(self):
        sentinel = "sk-SENTINEL-LEAK-CHECK-9999"
        codex_same = {
            "id": "shared-1", "app_type": "codex", "name": "SharedVendor",
            "cfg": {"env": {}},
        }
        claude_same = {
            "id": "shared-1", "app_type": "claude", "name": "SharedVendor",
            "cfg": {"env": {
                "ANTHROPIC_AUTH_TOKEN": sentinel,
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "glm-5-turbo",
                "ANTHROPIC_DEFAULT_FABLE_MODEL": "glm-5-fable",
                "ANTHROPIC_MODEL": "glm-5-main",
            }},
        }
        make_db(
            self.db,
            [codex_same, claude_same],
            endpoints=[
                ("shared-1", "codex", "https://codex.invalid/v1"),
                ("shared-1", "claude", "https://claude.invalid/anthropic"),
            ],
        )
        out = io.StringIO()
        with redirect_stdout(out):
            cc_switch.cmd_list(Namespace(human=False))
        raw = out.getvalue()
        self.assertNotIn(sentinel, raw)
        items = {(p["id"], p["app_type"]): p for p in json.loads(raw)}
        c_item = items[("shared-1", "claude")]
        self.assertEqual(c_item["endpoint"], "https://claude.invalid/anthropic")
        self.assertTrue(c_item["direct_usable"])
        self.assertIn("glm-5-fable", c_item["extra_models"])
        self.assertIn("glm-5-main", c_item["extra_models"])

        code, sout, serr, call = self.run_exec(provider="SharedVendor")
        self.assertEqual(code, 0, serr)
        self.assertEqual(call.kwargs["env"]["ANTHROPIC_BASE_URL"], "https://claude.invalid/anthropic")
        self.assertEqual(call.kwargs["env"]["ANTHROPIC_AUTH_TOKEN"], sentinel)
        self.assertNotIn(sentinel, sout + serr)

    def test_duplicate_name_in_claude_rejects_and_provider_id_disambiguates(self):
        sentinel = "sk-SENTINEL-DUP-8888"
        a = {
            "id": "dup-a", "app_type": "claude", "name": "DupClaude",
            "cfg": {"env": {"ANTHROPIC_BASE_URL": "https://a.invalid", "ANTHROPIC_AUTH_TOKEN": sentinel,
                            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "m-a"}},
        }
        b = {
            "id": "dup-b", "app_type": "claude", "name": "DupClaude",
            "cfg": {"env": {"ANTHROPIC_BASE_URL": "https://b.invalid", "ANTHROPIC_AUTH_TOKEN": sentinel,
                            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "m-b"}},
        }
        make_db(self.db, [a, b])
        code, sout, serr, call = self.run_exec(provider="DupClaude")
        self.assertEqual(code, 2)
        self.assertIsNone(call)
        self.assertIn("dup-a", serr)
        self.assertIn("dup-b", serr)
        self.assertNotIn(sentinel, sout + serr)

        code2, sout2, serr2, call2 = self.run_exec(provider=None, provider_id="dup-b")
        self.assertEqual(code2, 0, serr2)
        self.assertEqual(call2.kwargs["env"]["ANTHROPIC_BASE_URL"], "https://b.invalid")
        self.assertNotIn(sentinel, sout2 + serr2)

    def test_missing_meta_column_is_backward_compatible(self):
        sentinel = "sk-SENTINEL-LEGACY-7777"
        legacy = {
            "id": "leg-1", "app_type": "claude", "name": "Legacy",
            "cfg": {"env": {"ANTHROPIC_BASE_URL": "https://leg.invalid", "ANTHROPIC_AUTH_TOKEN": sentinel,
                            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "m-leg"}},
        }
        make_db(self.db, [legacy], with_meta=False, ep_with_app_type=False)
        code, sout, serr, call = self.run_exec(provider="Legacy")
        self.assertEqual(code, 0, serr)
        self.assertEqual(call.kwargs["env"]["ANTHROPIC_AUTH_TOKEN"], sentinel)
        self.assertNotIn(sentinel, sout + serr)

    def test_meta_rejects_non_anthropic_and_managed_account_and_cleans_env_bidirectionally(self):
        sentinel = "sk-SENTINEL-META-6666"
        non_anth = {
            "id": "p-oai", "app_type": "claude", "name": "OpenAICompat",
            "cfg": {"env": {"ANTHROPIC_BASE_URL": "https://oai.invalid", "ANTHROPIC_AUTH_TOKEN": sentinel,
                            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "m"}},
            "meta": {"apiFormat": "openai_chat"},
        }
        managed = {
            "id": "p-oauth", "app_type": "claude", "name": "ManagedOAuth",
            "cfg": {"env": {"ANTHROPIC_BASE_URL": "https://oauth.invalid", "ANTHROPIC_AUTH_TOKEN": sentinel,
                            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "m"}},
            "meta": {"authBinding": {"source": "managed_account"}},
        }
        api_key_card = {
            "id": "p-key", "app_type": "claude", "name": "ApiKeyCard",
            "cfg": {"env": {"ANTHROPIC_BASE_URL": "https://key.invalid", "ANTHROPIC_API_KEY": sentinel,
                            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "m-key"}},
            "meta": {"apiKeyField": "ANTHROPIC_API_KEY"},
        }
        make_db(self.db, [non_anth, managed, api_key_card])

        for name in ("OpenAICompat", "ManagedOAuth"):
            code, sout, serr, call = self.run_exec(provider=name)
            self.assertEqual(code, 3, f"{name} should exit 3: {serr}")
            self.assertIsNone(call)
            self.assertNotIn(sentinel, sout + serr)

        # 宿主环境残留 ANTHROPIC_AUTH_TOKEN 与 ANTHROPIC_BASE_URL 时，双向清理并覆写。
        with mock.patch.dict(os.environ, {
            "ANTHROPIC_AUTH_TOKEN": "sk-HOST-STALE-TOKEN",
            "ANTHROPIC_BASE_URL": "https://stale.host.invalid",
        }):
            code, sout, serr, call = self.run_exec(provider="ApiKeyCard")
        self.assertEqual(code, 0, serr)
        env = call.kwargs["env"]
        self.assertEqual(env["ANTHROPIC_API_KEY"], sentinel)
        self.assertNotIn("ANTHROPIC_AUTH_TOKEN", env)
        self.assertEqual(env["ANTHROPIC_BASE_URL"], "https://key.invalid")
        self.assertNotIn(sentinel, sout + serr)

    def test_sanitize_endpoint_strips_credentials_with_and_without_scheme(self):
        self.assertEqual(
            cc_switch._sanitize_endpoint("https://user:secret@relay.invalid:8443/v1?api_key=abc#frag"),
            "https://relay.invalid:8443/v1",
        )
        self.assertEqual(
            cc_switch._sanitize_endpoint("alice:topsecret@relay.invalid/v1?token=xyz"),
            "relay.invalid/v1",
        )
        self.assertNotIn("topsecret", cc_switch._sanitize_endpoint("alice:topsecret@relay.invalid/v1"))


if __name__ == "__main__":
    unittest.main()
