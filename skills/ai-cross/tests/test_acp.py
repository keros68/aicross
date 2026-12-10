# ACP 通道的单元测试：用同目录的 fake_acp.py 当对方，不跑任何真实 CLI、不发网络请求。
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, os.path.dirname(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "references"))
import acp_client
import dispatch
import inventory

FAKE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fake_acp.py")


def fake_cmd(*flags):
    return [sys.executable, FAKE, *flags]


class TestClient(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.cwd = self.tmp.name

    def test_sets_model_and_thinking_and_reads_answer(self):
        got = acp_client.prompt_once(fake_cmd(), self.cwd, "hi", 30, model="model-b", thinking="xhigh",
                                     env=dict(os.environ, AI_CROSS_PEER="1"))
        self.assertEqual(got["error"], "")
        self.assertIn("model=vendor/model-b", got["answer"])  # 去掉前缀也认得出同一个模型
        self.assertIn("thinking=max", got["answer"])           # xhigh 落到对方的 max
        self.assertIn("peer=1", got["answer"])
        self.assertEqual(got["model"], "vendor/model-b")
        self.assertEqual(got["usage"]["inputTokens"], 100)

    def test_rejected_thinking_falls_back_to_default(self):
        got = acp_client.prompt_once(fake_cmd("--reject-thinking"), self.cwd, "hi", 30, thinking="low")
        self.assertEqual(got["error"], "")
        self.assertIn("thinking=high", got["answer"])
        self.assertEqual(got["thinking"], "high")

    def test_legacy_model_field(self):
        got = acp_client.prompt_once(fake_cmd("--legacy-models"), self.cwd, "hi", 30, model="vendor/model-b")
        self.assertIn("model=vendor/model-b", got["answer"])
        self.assertEqual(got["model"], "")  # set_model 不报告结果：不核对，不拿发出的值充数

    def test_identity_comes_from_the_server_not_the_request(self):
        got = acp_client.prompt_once(fake_cmd("--bare-set"), self.cwd, "hi", 30, model="vendor/model-b")
        self.assertEqual(got["model"], "")
        got = acp_client.prompt_once(fake_cmd("--stale-model"), self.cwd, "hi", 30, model="vendor/model-b")
        self.assertEqual(got["model"], "vendor/model-a")

    def test_unknown_model_is_an_error_not_a_silent_default(self):
        got = acp_client.prompt_once(fake_cmd(), self.cwd, "hi", 30, model="model-z")
        self.assertIn("不在它的清单里", got["error"])
        self.assertEqual(got["answer"], "")

    def test_permission_requests_are_rejected(self):
        got = acp_client.prompt_once(fake_cmd("--permission"), self.cwd, "hi", 30)
        self.assertIn('perm={"optionId": "no", "outcome": "selected"}', got["answer"])
        self.assertEqual(got["denied"], ["Write a.txt"])
        self.assertEqual(got["tools"], 1)

    def test_fs_requests_get_an_error(self):
        got = acp_client.prompt_once(fake_cmd("--fs"), self.cwd, "hi", 30)
        self.assertIn("fs=-32601", got["answer"])

    def test_auth_failure(self):
        got = acp_client.prompt_once(fake_cmd("--auth-fail"), self.cwd, "hi", 30)
        self.assertEqual(got["error_kind"], "auth")

    def test_process_exit_carries_stderr(self):
        got = acp_client.prompt_once(fake_cmd("--exit"), self.cwd, "hi", 30)
        self.assertEqual(got["error_kind"], "auth")
        self.assertIn("not logged in", got["error"])

    def test_timeout_ends_the_process(self):
        got = acp_client.prompt_once(fake_cmd("--hang"), self.cwd, "hi", 3)
        self.assertEqual(got["error_kind"], "timeout")

    def test_missing_command(self):
        got = acp_client.prompt_once([os.path.join(self.cwd, "no-such-agent")], self.cwd, "hi", 5)
        self.assertIn("命令起不来", got["error"])

    def test_list_models(self):
        models, current = acp_client.list_models(fake_cmd(), self.cwd, timeout=20)
        self.assertEqual(models, ["vendor/model-a", "vendor/model-b"])
        self.assertEqual(current, "vendor/model-a")


class TestDispatchChannel(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.cwd = self.tmp.name

    def pick(self, *flags, model="vendor/model-a"):
        return {"id": "acp-fake.x", "channel": "acp:fake", "kind": "acp", "vendor": "Google", "billing": "subscription",
                "isolation": "partial", "tier": "high", "model": model, "path": sys.executable,
                "args": [FAKE, *flags]}

    def test_ok_with_identity_and_usage(self):
        with mock.patch.object(dispatch, "record_usage"):
            out = dispatch.call(self.pick(), "hi", self.cwd, 30, "high", None)
        self.assertEqual(out["status"], "ok")
        self.assertEqual(out["identity"], "vendor/model-a")
        self.assertEqual(out["usage"][0]["input_uncached"], 70)
        self.assertEqual(out["usage"][0]["cache_read"], 30)

    def test_server_reporting_another_model_is_identity_mismatch(self):
        with mock.patch.object(dispatch, "record_usage"):
            out = dispatch.call(self.pick("--stale-model", model="vendor/model-b"), "hi", self.cwd, 30, "high", None)
        self.assertEqual(out["status"], "identity_mismatch")
        self.assertIn("vendor/model-a", out["error"])

    def test_route_names_the_acp_program(self):
        self.assertIn("经 acp:fake", dispatch.who(self.pick()))

    def test_empty_answer_is_not_ok(self):
        with mock.patch.object(dispatch, "record_usage"):
            out = dispatch.call(self.pick("--empty"), "hi", self.cwd, 30, "high", None)
        self.assertEqual(out["status"], "error")
        self.assertIn("没有给出回答", out["error"])

    def test_timeout_status(self):
        with mock.patch.object(dispatch, "record_usage"):
            out = dispatch.call(self.pick("--hang"), "hi", self.cwd, 3, "high", None)
        self.assertEqual(out["status"], "timeout")

    def test_denied_requests_are_reported(self):
        with mock.patch.object(dispatch, "record_usage"):
            out = dispatch.call(self.pick("--permission"), "hi", self.cwd, 30, "high", None)
        self.assertEqual(out["status"], "ok")
        self.assertEqual(out["denied"], ["Write a.txt"])
        self.assertIn("已全部拒绝", dispatch.denied_note(self.pick(), out["denied"]))

    def test_xhigh_kept_for_acp(self):
        with mock.patch.object(dispatch, "record_usage"):
            out = dispatch.call(self.pick(), "hi", self.cwd, 30, "xhigh", None)
        self.assertEqual(out["thinking"], "max")

    def test_moved_note_names_the_reason(self):
        kinds = dispatch.watched([self.pick(), {"channel": "codex"}])
        self.assertEqual(kinds, ["acp"])
        self.assertIn("ACP 通道", dispatch.moved_note(kinds, ["a.py"]))


class TestRegistryAndProbe(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        p = mock.patch.dict(os.environ, {"AICROSS_HOME": str(Path(self.tmp.name) / "data")})
        p.start()
        self.addCleanup(p.stop)

    def test_builtin_registry_has_no_native_channels(self):
        ids = {a["id"] for a in inventory.acp_agents()}
        self.assertTrue(ids)
        self.assertFalse(ids & {"claude", "codex", "kimi", "agy", "pi"})

    def test_user_registry_adds_and_overrides(self):
        user = inventory.data_root() / "skill" / "acp-agents.json"
        user.parent.mkdir(parents=True)
        user.write_text(json.dumps([
            {"id": "qwen", "find": ["my-qwen"], "args": ["--acp"], "vendor": "Alibaba"},
            {"id": "mine", "find": ["mine"], "args": ["serve"]},
            {"id": "Bad Id", "find": ["x"]},
        ]), encoding="utf-8")
        agents = {a["id"]: a for a in inventory.acp_agents()}
        self.assertEqual(agents["qwen"]["find"], ["my-qwen"])
        self.assertIn("mine", agents)
        self.assertNotIn("Bad Id", agents)

    def test_probe_reads_models_and_applies_vendor(self):
        agent = {"id": "fake", "find": ["python"], "args": [FAKE], "vendor": "gemini"}
        ch = inventory.probe_acp(agent, sys.executable)
        self.assertEqual(ch["id"], "acp:fake")
        self.assertEqual(ch["isolation"], "partial")
        self.assertEqual([m["id"] for m in ch["models"]], ["vendor/model-a", "vendor/model-b"])
        self.assertEqual({m["vendor"] for m in ch["models"]}, {"Google"})
        self.assertEqual(ch["preferred_model"], "vendor/model-a")

    def test_probe_failure_lists_channel_with_reason(self):
        agent = {"id": "fake", "find": ["python"], "args": [FAKE, "--auth-fail"], "login": "fake login"}
        ch = inventory.probe_acp(agent, sys.executable)
        self.assertEqual(ch["models"], [])
        self.assertIn("登录：fake login", ch["source"])


class TestChildEnv(unittest.TestCase):
    """宿主（Antigravity run_command）注入的临时代理与证书不传给被派方。"""

    def env_with(self, values, original=None):
        orig = {k.upper(): v for k, v in (original or {}).items()}
        clean = {k: v for k, v in os.environ.items()
                 if k.upper() not in {n.upper() for n in inventory.SANDBOX_PROXY_VARS + inventory.SANDBOX_CA_VARS}}
        with mock.patch.dict(os.environ, {**clean, **values}, clear=True):
            return inventory.child_env({"AI_CROSS_PEER": "1"}, original=lambda name: orig.get(name.upper()))

    def get(self, env, name):
        return env.get(name.upper() if os.name == "nt" else name)

    def test_injection_is_undone_and_user_proxy_restored(self):
        cert = os.path.join(tempfile.gettempdir(), "proxy_cert_42.pem")
        env = self.env_with({"HTTPS_PROXY": "http://127.0.0.1:53111", "npm_config_cafile": cert,
                             "PIP_CERT": cert, "ALL_PROXY": "http://127.0.0.1:7890"},
                            original={"HTTPS_PROXY": "http://127.0.0.1:7890"})
        self.assertEqual(self.get(env, "HTTPS_PROXY"), "http://127.0.0.1:7890")
        self.assertIsNone(self.get(env, "npm_config_cafile"))
        self.assertIsNone(self.get(env, "PIP_CERT"))
        self.assertEqual(self.get(env, "ALL_PROXY"), "http://127.0.0.1:7890")
        self.assertEqual(env["AI_CROSS_PEER"], "1")

    def test_without_temp_cert_nothing_changes(self):
        env = self.env_with({"HTTPS_PROXY": "http://127.0.0.1:53111", "SSL_CERT_FILE": "corp.pem"})
        self.assertEqual(self.get(env, "HTTPS_PROXY"), "http://127.0.0.1:53111")
        self.assertEqual(self.get(env, "SSL_CERT_FILE"), "corp.pem")



class TestDispatchProxy(unittest.TestCase):
    """派发代理（与引擎 startup_env.rs 同一规则）。"""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        p = mock.patch.dict(os.environ, {"AICROSS_HOME": str(root / "data")})
        p.start()
        self.addCleanup(p.stop)
        h = mock.patch.object(inventory, "HOME", root)
        h.start()
        self.addCleanup(h.stop)

    def set_setting(self, value):
        path = inventory.data_root() / "dispatch-settings.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps({"dispatchProxy": value}), encoding="utf-8")

    def key(self, name):
        return name.upper() if os.name == "nt" else name

    def test_setting_values(self):
        self.assertEqual(inventory.dispatch_proxy_setting(), "")
        for raw, want in (("System", "system"), ("127.0.0.1:7891", "http://127.0.0.1:7891"),
                          ("socks5://h:1080/", "socks5://h:1080"), ("7891", ""), ("http://h", "")):
            self.set_setting(raw)
            self.assertEqual(inventory.dispatch_proxy_setting(), want, raw)

    def test_fixed_and_system_modes(self):
        env = {self.key("HTTPS_PROXY"): "http://127.0.0.1:7890", self.key("ALL_PROXY"): "x"}
        self.assertFalse(inventory.apply_dispatch_proxy(env, "http://127.0.0.1:7891"))
        self.assertEqual(env[self.key("HTTPS_PROXY")], "http://127.0.0.1:7891")
        self.assertNotIn(self.key("ALL_PROXY"), env)
        env = {self.key("HTTP_PROXY"): "http://127.0.0.1:7890"}
        inventory.apply_dispatch_proxy(env, "system", system=lambda: "http://127.0.0.1:7892")
        self.assertEqual(env[self.key("HTTP_PROXY")], "http://127.0.0.1:7892")
        env = {self.key("HTTP_PROXY"): "http://127.0.0.1:7890"}
        self.assertTrue(inventory.apply_dispatch_proxy(env, ""))
        self.assertEqual(env[self.key("HTTP_PROXY")], "http://127.0.0.1:7890")

    def test_claude_settings_network_keys_only_when_following_env(self):
        claude = Path(self.tmp.name) / ".claude"
        claude.mkdir()
        (claude / "settings.json").write_text(json.dumps({"env": {
            "HTTPS_PROXY": "http://127.0.0.1:7891", "ANTHROPIC_AUTH_TOKEN": "secret", "OTEL_LOGS_EXPORTER": "otlp"}}),
            encoding="utf-8")
        self.assertEqual(inventory.claude_settings_network_env(), {"HTTPS_PROXY": "http://127.0.0.1:7891"})
        self.set_setting("system")
        self.assertEqual(inventory.claude_settings_network_env(), {})



class TestDispatchProxy(unittest.TestCase):
    """派发代理（与引擎 startup_env.rs 同一规则）。"""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        p = mock.patch.dict(os.environ, {"AICROSS_HOME": str(root / "data")})
        p.start()
        self.addCleanup(p.stop)
        h = mock.patch.object(inventory, "HOME", root)
        h.start()
        self.addCleanup(h.stop)

    def set_setting(self, value):
        path = inventory.data_root() / "dispatch-settings.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps({"dispatchProxy": value}), encoding="utf-8")

    def key(self, name):
        return name.upper() if os.name == "nt" else name

    def test_setting_values(self):
        self.assertEqual(inventory.dispatch_proxy_setting(), "")
        for raw, want in (("System", "system"), ("127.0.0.1:7891", "http://127.0.0.1:7891"),
                          ("socks5://h:1080/", "socks5://h:1080"), ("7891", ""), ("http://h", "")):
            self.set_setting(raw)
            self.assertEqual(inventory.dispatch_proxy_setting(), want, raw)

    def test_fixed_and_system_modes(self):
        env = {self.key("HTTPS_PROXY"): "http://127.0.0.1:7890", self.key("ALL_PROXY"): "x"}
        self.assertFalse(inventory.apply_dispatch_proxy(env, "http://127.0.0.1:7891"))
        self.assertEqual(env[self.key("HTTPS_PROXY")], "http://127.0.0.1:7891")
        self.assertNotIn(self.key("ALL_PROXY"), env)
        env = {self.key("HTTP_PROXY"): "http://127.0.0.1:7890"}
        inventory.apply_dispatch_proxy(env, "system", system=lambda: "http://127.0.0.1:7892")
        self.assertEqual(env[self.key("HTTP_PROXY")], "http://127.0.0.1:7892")
        env = {self.key("HTTP_PROXY"): "http://127.0.0.1:7890"}
        self.assertTrue(inventory.apply_dispatch_proxy(env, ""))
        self.assertEqual(env[self.key("HTTP_PROXY")], "http://127.0.0.1:7890")

    def test_claude_settings_network_keys_only_when_following_env(self):
        claude = Path(self.tmp.name) / ".claude"
        claude.mkdir()
        (claude / "settings.json").write_text(json.dumps({"env": {
            "HTTPS_PROXY": "http://127.0.0.1:7891", "ANTHROPIC_AUTH_TOKEN": "secret", "OTEL_LOGS_EXPORTER": "otlp"}}),
            encoding="utf-8")
        self.assertEqual(inventory.claude_settings_network_env(), {"HTTPS_PROXY": "http://127.0.0.1:7891"})
        self.set_setting("system")
        self.assertEqual(inventory.claude_settings_network_env(), {})


if __name__ == "__main__":
    unittest.main()
