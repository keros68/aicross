"""ai-cross 的最小 ACP（Agent Client Protocol）客户端，只用标准库。

供 inventory.py 读模型清单、dispatch.py 派发。约定：
- 客户端不提供文件与终端能力：对方的 fs/*、terminal/* 请求一律回错误，读文件只能用它自带的只读工具。
- 对方的权限请求（写文件、跑命令等）一律拒绝；拒不掉的选项（没有 reject 类）就取消。
  这依赖对方在默认模式下会为写与命令申请权限；不申请就动手的工具拦不住，所以派发后仍要核对文件变化。
- 判定成功看回答正文，不看退出码。超时结束整个进程树（Windows 上 .cmd 包装的 node 子进程也一并结束）。
"""
import json
import os
import queue
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

PROTOCOL_VERSION = 1
CLIENT_CAPS = {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False}
AUTH_SIGNS = re.compile(r"(?i)auth(entication)? required|not (logged|signed) in|unauthori[sz]ed|login|未登录|请先登录")
# 我方思考档 → 对方配置项里可能的取值，按先后找第一个存在的
THINK_VALUES = {
    "off": ("off", "none", "disabled", "minimal", "low"),
    "low": ("low", "minimal"),
    "mid": ("medium", "mid", "high"),
    "high": ("high",),
    "xhigh": ("xhigh", "max", "high"),
    "max": ("max", "xhigh", "high"),
}
EFFORT_SUFFIXES = ("xhigh", "medium", "high", "low", "max")


class AcpError(Exception):
    def __init__(self, message, kind="error"):
        super().__init__(message)
        self.kind = kind  # error / timeout / auth


def kill_tree(proc):
    if proc.poll() is not None:
        return
    if sys.platform == "win32":
        try:
            subprocess.run(["taskkill.exe", "/PID", str(proc.pid), "/T", "/F"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5)
        except (OSError, subprocess.TimeoutExpired):
            pass
    else:
        import signal
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
    if proc.poll() is None:
        proc.kill()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        pass


def _config_options(result):
    opts = (result or {}).get("configOptions")
    return [o for o in opts if isinstance(o, dict)] if isinstance(opts, list) else []


def _option(options, category):
    return next((o for o in options if o.get("category") == category or o.get("id") == category), None)


def _values(option):
    vals = []
    for item in option.get("options") or []:
        if isinstance(item, dict) and isinstance(item.get("value"), str):
            vals.append(item["value"])
        elif isinstance(item, dict) and isinstance(item.get("options"), list):  # 分组的选项
            vals.extend(o["value"] for o in item["options"] if isinstance(o, dict) and isinstance(o.get("value"), str))
    return vals


def models_of(result):
    """session/new 的返回里读模型清单与当前模型：先认 configOptions，再认旧的 models 字段。"""
    model_opt = _option(_config_options(result), "model")
    if model_opt:
        return _values(model_opt), model_opt.get("currentValue")
    legacy = (result or {}).get("models") or {}
    ids = [m.get("modelId") for m in legacy.get("availableModels") or [] if isinstance(m, dict) and m.get("modelId")]
    return ids, legacy.get("currentModelId")


def _strip_effort_suffix(name):
    lowered = (name or "").strip().lower()
    for suffix in EFFORT_SUFFIXES:
        if lowered.endswith("-" + suffix) and len(lowered) > len(suffix) + 1:
            return lowered[:-(len(suffix) + 1)], suffix
    return lowered, None


def same_model(a, b):
    """kimi-code/k3.1-pro 与 k3.1-pro、gemini-4-hydrogen-low 与 gemini-4-hydrogen 视为同一个。"""
    norm = lambda s: (s or "").strip().lower().rsplit("/", 1)[-1]  # noqa: E731
    if not a or not b:
        return False
    na, nb = norm(a), norm(b)
    return na == nb or _strip_effort_suffix(na)[0] == _strip_effort_suffix(nb)[0]


def _extract_tool_paths(call):
    paths = []
    def add(val):
        if isinstance(val, str) and val.strip():
            paths.append(val.strip())
    for loc in call.get("locations") or []:
        if isinstance(loc, dict):
            add(loc.get("path") or loc.get("Path"))
    for key in ("args", "rawInput"):
        obj = call.get(key)
        if not isinstance(obj, dict):
            continue
        for field in ("Path", "path", "file_path", "filePath", "DirectoryPath", "directory_path",
                      "SearchPath", "search_path", "TargetFile", "target_file"):
            add(obj.get(field))
        for list_field in ("paths", "Paths"):
            for item in obj.get(list_field) or []:
                add(item)
        for edits_field in ("edits", "Edits"):
            for item in obj.get(edits_field) or []:
                if isinstance(item, dict):
                    add(item.get("path") or item.get("Path"))
    return paths


def _is_within_cwd(candidate, cwd):
    try:
        root = Path(cwd).resolve(strict=True)
        raw = Path(candidate)
        target = raw if raw.is_absolute() else (root / raw)
        # 逐级解析已存在前缀（含软链接与 Windows junction），防悬空链接与 .. 越界
        acc = Path(target.anchor) if target.anchor else root
        parts = target.parts[1:] if target.anchor else target.parts
        for part in parts:
            if part in ("", "."):
                continue
            if part == "..":
                if os.path.lexists(acc):
                    acc = acc.resolve(strict=True)
                parent = acc.parent
                if parent == acc:
                    return False
                acc = parent
            else:
                acc = acc / part
                if os.path.lexists(acc):
                    acc = acc.resolve(strict=True)
        norm_root = os.path.normcase(str(root))
        norm_acc = os.path.normcase(str(acc))
        return norm_acc == norm_root or norm_acc.startswith(norm_root + os.sep)
    except (OSError, RuntimeError, ValueError):
        return False


def _paths_within_cwd(call, cwd):
    paths = _extract_tool_paths(call)
    return bool(paths) and all(_is_within_cwd(p, cwd) for p in paths)


class Session:
    """一个 ACP 子进程。用 with 打开，退出时结束进程树。"""

    def __init__(self, cmd, cwd, env=None, log=None, allow_read_in_cwd=False):
        self.cmd, self.cwd, self.env, self.log = cmd, cwd, env, log
        self.allow_read_in_cwd = allow_read_in_cwd
        self.proc = None
        self.inbox = queue.Queue()
        self.stderr = []
        self.next_id = 0
        self.text = []          # 回答正文；遇到工具调用另起一段
        self.denied = []        # 被拒绝的权限请求标题
        self.tools = 0
        self.usage = {}
        self.session_id = None

    def __enter__(self):
        try:
            self.proc = subprocess.Popen(
                self.cmd, cwd=self.cwd, env=self.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace",
                start_new_session=sys.platform != "win32",
            )
        except OSError as e:
            raise AcpError(f"命令起不来：{e}")
        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()
        return self

    def __exit__(self, *exc):
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except OSError:
            pass
        kill_tree(self.proc)
        for pipe in (self.proc.stdout, self.proc.stderr):
            try:
                pipe.close()
            except (OSError, ValueError):
                pass  # 读线程正在读时关闭可能报错，进程已结束，忽略
        return False

    def _read_stdout(self):
        for line in self.proc.stdout:
            self.inbox.put(line)
        self.inbox.put(None)

    def _read_stderr(self):
        for line in self.proc.stderr:
            if len(self.stderr) < 400:
                self.stderr.append(line)

    def stderr_tail(self, n=400):
        return "".join(self.stderr).strip()[-n:]

    def _send(self, message):
        try:
            self.proc.stdin.write(json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False) + "\n")
            self.proc.stdin.flush()
        except (OSError, ValueError):
            pass  # 对方已退出：读循环会拿到结束信号

    def _note(self, text):
        if self.log is not None:
            self.log.append(text)

    def _handle(self, message):
        """对方发来的通知与请求。"""
        method = message.get("method")
        params = message.get("params") or {}
        if method == "session/update":
            update = params.get("update") or {}
            kind = update.get("sessionUpdate")
            if kind == "agent_message_chunk":
                content = update.get("content") or {}
                if content.get("type") == "text":
                    if not self.text:
                        self.text.append("")
                    self.text[-1] += content.get("text", "")
            elif kind == "tool_call":
                self.tools += 1
                self._note(f"[工具] {update.get('kind') or ''} {update.get('title') or ''}".rstrip())
                if self.text and self.text[-1].strip():
                    self.text.append("")
            return
        if "id" not in message:
            return
        if method == "session/request_permission":
            call = params.get("toolCall") or {}
            title = call.get("title") or call.get("kind") or "未命名操作"
            kind = (call.get("kind") or "").strip().lower()
            options = params.get("options") or []
            if self.allow_read_in_cwd and kind in ("read", "search", "list") and _paths_within_cwd(call, self.cwd):
                allow = next((o for o in options if isinstance(o, dict) and o.get("kind") == "allow_once"), None)
                if allow:
                    self._note(f"[放行只读] {title}")
                    self._send({"id": message["id"], "result": {"outcome": {"outcome": "selected", "optionId": allow["optionId"]}}})
                    return
            self.denied.append(title)
            self._note(f"[已拒绝] {title}")
            reject = next((o for rk in ("reject_once", "reject_always") for o in options
                           if isinstance(o, dict) and o.get("kind") == rk), None)
            outcome = {"outcome": "selected", "optionId": reject["optionId"]} if reject else {"outcome": "cancelled"}
            self._send({"id": message["id"], "result": {"outcome": outcome}})
            return
        # fs/*、terminal/* 与其他客户端能力都不提供
        self._send({"id": message["id"], "error": {"code": -32601, "message": "not provided by this client"}})

    def request(self, method, params, deadline):
        self.next_id += 1
        rid = self.next_id
        self._send({"id": rid, "method": method, "params": params})
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                raise AcpError("超时", "timeout")
            try:
                line = self.inbox.get(timeout=min(1.0, left))
            except queue.Empty:
                continue
            if line is None:
                tail = self.stderr_tail()
                kind = "auth" if AUTH_SIGNS.search(tail) else "error"
                raise AcpError(f"进程退出（退出码 {self.proc.poll()}）" + (f"：{tail}" if tail else ""), kind)
            line = line.strip()
            if not line.startswith("{"):
                continue  # 启动横幅等非协议输出
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if not isinstance(message, dict):
                continue
            if message.get("method"):
                self._handle(message)
                continue
            if message.get("id") != rid:
                continue
            if "error" in message:
                err = message["error"] or {}
                text = f"{err.get('message') or ''} {json.dumps(err.get('data'), ensure_ascii=False) if err.get('data') else ''}".strip()
                kind = "auth" if err.get("code") == -32000 or AUTH_SIGNS.search(text) else "error"
                raise AcpError(f"{method} 失败：{text[:300] or err}", kind)
            return message.get("result") or {}

    def open(self, deadline):
        init = self.request("initialize", {"protocolVersion": PROTOCOL_VERSION, "clientCapabilities": CLIENT_CAPS},
                            deadline)
        opened = self.request("session/new", {"cwd": self.cwd, "mcpServers": []}, deadline)
        self.session_id = opened.get("sessionId")
        if not self.session_id:
            raise AcpError("session/new 没有返回会话 ID")
        self.caps = init.get("agentCapabilities") or {}
        return opened

    def set_option(self, option, value, deadline):
        result = self.request("session/set_config_option",
                              {"sessionId": self.session_id, "configId": option["id"], "value": value}, deadline)
        return result

    def close(self, deadline):
        if (self.caps.get("sessionCapabilities") or {}).get("close") is not None:
            try:
                self.request("session/close", {"sessionId": self.session_id}, min(deadline, time.monotonic() + 5))
            except AcpError:
                pass


def list_models(cmd, cwd, timeout=25, env=None):
    """只开一个会话读模型清单，不发提示词。返回 (模型列表, 当前模型)；失败抛 AcpError。"""
    deadline = time.monotonic() + timeout
    with Session(cmd, cwd, env) as s:
        opened = s.open(deadline)
        models, current = models_of(opened)
        s.close(deadline)
    return models, current


def prompt_once(cmd, cwd, prompt, timeout, model=None, thinking=None, env=None, allow_read_in_cwd=False):
    """开一个会话、设模型与思考档、发一次提示词。不抛异常：出错时 error 非空，error_kind 为 error / timeout / auth。

    返回 dict：answer、model、thinking、denied（被拒的权限请求）、tools、usage、log、stop、error、error_kind。
    model 是对方会话报告的当前模型（session/new 或设模型后回的配置项），不是应答里的模型；对方不报告时为空。
    """
    log = []
    out = {"answer": "", "model": "", "thinking": None, "denied": [], "tools": 0, "usage": {}, "log": log,
           "stop": "", "stderr": "", "error": "", "error_kind": ""}
    try:
        _prompt(cmd, cwd, prompt, time.monotonic() + timeout, model, thinking, env, out, allow_read_in_cwd)
    except AcpError as e:
        out["error"], out["error_kind"] = str(e), e.kind
    return out


def _prompt(cmd, cwd, prompt, deadline, model, thinking, env, out, allow_read_in_cwd=False):
    with Session(cmd, cwd, env, out["log"], allow_read_in_cwd=allow_read_in_cwd) as s:
        try:
            opened = s.open(deadline)
            options = _config_options(opened)
            models, current = models_of(opened)
            _, suffix_thinking = _strip_effort_suffix(model)
            if suffix_thinking:
                thinking = "mid" if suffix_thinking == "medium" else suffix_thinking
            if model and not same_model(model, current):
                match = next((m for m in models if m == model), None) or next((m for m in models if same_model(m, model)), None)
                if not match:
                    raise AcpError(f"模型 {model} 不在它的清单里（{'、'.join(models[:12]) or '没有列出模型'}）")
                model_opt = _option(options, "model")
                current = ""  # 真身只取对方报告的值：对方设完不回配置项时留空，不拿我方发出的值充数
                if model_opt:
                    changed = _config_options(s.set_option(model_opt, match, deadline))
                    # 换模型后可选的思考档会变（如高速模型不支持思考）：对方回了新配置项就以它为准
                    options = changed or options
                    current = (_option(changed, "model") or {}).get("currentValue") or ""
                else:
                    s.request("session/set_model", {"sessionId": s.session_id, "modelId": match}, deadline)
            out["model"] = current or ""
            think_opt = _option(options, "thought_level")
            if thinking and think_opt:
                values = _values(think_opt)
                want = next((v for v in THINK_VALUES.get(thinking, ()) if v in values), None)
                if want and want != think_opt.get("currentValue"):
                    try:
                        s.set_option(think_opt, want, deadline)
                    except AcpError as e:
                        if e.kind == "timeout":
                            raise
                        want = None  # 这个模型不收这一档：用它自己的默认，不让整次派发失败
                        s._note(f"[思考档] 设置失败，用默认：{str(e)[:120]}")
                out["thinking"] = want or think_opt.get("currentValue")
            result = s.request("session/prompt",
                               {"sessionId": s.session_id, "prompt": [{"type": "text", "text": prompt}]}, deadline)
            out["stop"] = result.get("stopReason") or ""
            usage = result.get("usage")
            if isinstance(usage, dict):
                s.usage.update({k: v for k, v in usage.items() if isinstance(v, (int, float))})
            s.close(deadline)
        finally:
            out["answer"] = "\n\n".join(part.strip() for part in s.text if part.strip())
            out.update(denied=s.denied, tools=s.tools, usage=s.usage, stderr=s.stderr_tail(2000))
