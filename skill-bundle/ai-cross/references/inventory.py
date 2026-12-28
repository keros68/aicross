#!/usr/bin/env python3
"""
ai-cross 的盘点脚本：探测本机模型入口，把用户确认过的清单存成 manifest，派发时按它选人。

  detect [--human]        只读探测：各 CLI 的版本与路径、各自的模型清单事实源、cc-switch 供应商。
                          不登录、不发模型请求、不读密钥字段。ACP 工具（acp-agents.json 登记的）
                          各开一个空会话读模型清单，不发提示词，工作目录是 $AICROSS_HOME/scratch 下的空目录。
  save --plan FILE        把用户确认过的方案写进 manifest（同名条目覆盖，其余保留）。
       [--replace]        模型 ID 逐个对照探测结果，不在清单里的拒收。--replace 先清空旧条目。
  show [--human]          输出 manifest，标出超过 30 天未冒烟的条目。
  diff [--human]          重新探测，与上次确认时各通道的模型清单比对：新出现的模型、档位里已消失的模型、
                          还没纳入的通道。只报告，不改档位；会记下检查日期。
  pick --role reviewer|executor --host NAME
       [--author VENDOR|none] [--n N] [--tier low|mid|high]
                          选默认人选。reviewer 排除被审产出的厂商（默认是宿主厂商），
                          多选时各选不同厂商。
  set  [--smoke ENTRY=ok|fail[:原因]] [--billing ENTRY=subscription|per-call]
       [--reviewers A,B,...] [--executor ENTRY[:tier]] [--note 文本] [--remove ENTRY]
       [--tier ENTRY:TIER=MODEL] [--ack ENTRY|CHANNEL|all]
                          改 manifest 里的单项。--tier 换一个档位的模型（须在实读清单里，冒烟记录清空）；
                          --ack 把条目当前的模型清单或一个未纳入的通道记为已看过，diff 不再提示。

manifest 位置：$AICROSS_HOME/skill/manifest.json，未设 AICROSS_HOME 时是 ~/.aicross/skill/manifest.json。
它在用户主目录下，各宿主共用一份，skill 更新不影响它。

退出码：0 成功；1 没有可选的人选；2 参数或方案有误；3 还没有 manifest。
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
from contextlib import contextmanager
from concurrent.futures import ThreadPoolExecutor
from datetime import date, datetime
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
import cc_switch  # noqa: E402  同目录的只读桥，复用它的 provider 读取
import acp_client  # noqa: E402

HOME = Path.home()
SCHEMA = "ai-cross-manifest/1"
STALE_DAYS = 30
CHECK_DAYS = 7  # 超过这么久没跑 diff，pick / show 提示检查新模型
TIERS = ("low", "mid", "high")
BILLING = ("subscription", "unknown", "per-call")  # 也是选人时的先后顺序

# 模型 ID → 权重厂商。只收有把握的前缀；认不出的留空，由方案里的 vendor 字段申报。
VENDOR_RULES = (
    (r"^(claude|haiku|sonnet|opus|fable)", "Anthropic"),
    (r"^(gpt|o\d|codex|chatgpt)", "OpenAI"),
    (r"^gemini", "Google"),
    (r"^(glm|zai)", "Zhipu"),
    (r"^(kimi|k\d|moonshot)", "Moonshot"),
    (r"^deepseek", "DeepSeek"),
    (r"^(qwen|qwq)", "Alibaba"),
    (r"^minimax", "MiniMax"),
    (r"^grok", "xAI"),
    (r"^doubao", "ByteDance"),
    (r"^(step-|stepfun)", "StepFun"),
    (r"^ernie", "Baidu"),
    (r"^(mistral|codestral)", "Mistral"),
)

# 宿主 → 它自己的厂商。聚合型或底层不透明的宿主留空：不把宿主算作交叉验证的一方。
# 宿主名 → 厂商。aicross 生成的斜杠命令用它自己的宿主 id（claude / codex / kimi / pi / agy），
# 这里按别名一并认；pi 与 agy 的底层模型随配置变，不写死固定厂商。
HOST_VENDOR = {
    "claude-code": "Anthropic",
    "claude": "Anthropic",
    "codex": "OpenAI",
    "kimi": "Moonshot",
    "kimi-code": "Moonshot",
    "gemini-cli": "Google",
    "gemini": "Google",
    "qwen-code": "Alibaba",
    "qwen": "Alibaba",
    "grok": "xAI",
}

# 各通道做盲审时的隔离程度（依据见 channels.md 开头）：
# full = 空目录之外，用户级指令也已实测可隔离；partial = 只做到空目录。
ISOLATION = {"claude": "full", "pi": "full"}
CODEX_BLIND_MIN = (0, 169)  # 这一版起 codex 刷新登录时顺着符号链接改写原文件（0.169.0 实测）

# 只做存在检测的 CLI：独立 CLI 已下线或没有可读的模型清单
EXTRA_CLIS = ("aichat", "qoder")
ACP_REGISTRY = os.path.join(HERE, "acp-agents.json")


# 厂商的常见别称 → 规范名。方案和 --author 里手写的厂商名先过这张表，同一家才比得出来。
VENDOR_ALIASES = {
    "claude": "Anthropic", "智谱": "Zhipu", "z.ai": "Zhipu", "glm": "Zhipu",
    "kimi": "Moonshot", "月之暗面": "Moonshot", "gpt": "OpenAI", "chatgpt": "OpenAI",
    "gemini": "Google", "谷歌": "Google", "qwen": "Alibaba", "通义": "Alibaba",
    "阿里": "Alibaba", "百炼": "Alibaba", "grok": "xAI", "豆包": "ByteDance", "字节": "ByteDance",
    "阶跃": "StepFun", "百度": "Baidu", "文心": "Baidu",
}


def vendor_of(model_id):
    name = (model_id or "").strip().lower().rsplit("/", 1)[-1]
    for pattern, vendor in VENDOR_RULES:
        if re.search(pattern, name):
            return vendor
    return None


def canon_vendor(name):
    text = (name or "").strip()
    if not text:
        return None
    low = text.lower()
    for _, vendor in VENDOR_RULES:
        if vendor.lower() == low:
            return vendor
    return VENDOR_ALIASES.get(low, text)


def data_root():
    env = os.environ.get("AICROSS_HOME", "").strip()
    return Path(env) if env else HOME / ".aicross"


def codex_blind_home():
    """盲审用的 codex 配置目录：只放一个指向登录文件的符号链接，用户级指令、技能、MCP 都不在里面。

    不读也不复制登录文件的内容。建不了链接（Windows 没开开发者模式）或原位置已有别的文件时返回 None。
    """
    real = Path(os.environ.get("CODEX_HOME", "").strip() or HOME / ".codex") / "auth.json"
    if not real.is_file():
        return None
    home = data_root() / "codex-blind-home"
    link = home / "auth.json"
    try:
        home.mkdir(parents=True, exist_ok=True)
        if link.is_symlink():
            if Path(os.readlink(link)) != real:
                link.unlink()
                link.symlink_to(real)
        elif link.exists():
            return None
        else:
            link.symlink_to(real)
    except OSError:
        return None
    return home


def blind_isolation(name, path, version):
    """kimi、codex、agy 在盲审里能否做到完整隔离，看本机装的版本与参数。"""
    if name == "kimi":
        _, out = run_cli(path, ["--help"], timeout=20)
        return "full" if "--agent-file" in out else "partial"
    if name == "codex":
        m = re.search(r"(\d+)\.(\d+)", version or "")
        new_enough = bool(m) and (int(m.group(1)), int(m.group(2))) >= CODEX_BLIND_MIN
        return "full" if new_enough and codex_blind_home() else "partial"
    if name == "agy":
        _, out = run_cli(path, ["acp", "--help"], timeout=20)
        return "full" if "--gemini-dir" in out and "--include-default-customizations" in out else "partial"
    return ISOLATION.get(name, "partial")


def manifest_path():
    return data_root() / "skill" / "manifest.json"


# 宿主为命令注入的临时代理与证书（Antigravity 1.5.25–1.5.27 的 run_command，2026-12-10 实测清单）。
# 与 aicross 引擎 startup_env.rs 同一判据：至少一个证书变量指向 proxy_cert_*.pem 才算注入。
SANDBOX_PROXY_VARS = ("http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY")
SANDBOX_CA_VARS = ("AWS_CA_BUNDLE", "CURL_CA_BUNDLE", "GIT_SSL_CAINFO", "GRPC_DEFAULT_SSL_ROOTS_FILE_PATH",
                   "NODE_EXTRA_CA_CERTS", "npm_config_cafile", "PIP_CERT", "REQUESTS_CA_BUNDLE", "SSL_CERT_FILE")


def _temp_proxy_cert(value):
    name = re.split(r"[\\/]", value or "")[-1].lower()
    return name.startswith("proxy_cert_") and name.endswith(".pem")


def _loopback_proxy(value):
    rest = re.sub(r"^https?://", "", (value or "").strip().lower())
    return rest.startswith(("127.0.0.1:", "localhost:", "[::1]:"))


def _registry_env(name):
    """Windows 注册表里用户级、再系统级的环境变量值；其他系统拿不到原值。"""
    if os.name != "nt":
        return None
    import winreg
    for root, key in ((winreg.HKEY_CURRENT_USER, "Environment"),
                      (winreg.HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment")):
        try:
            with winreg.OpenKey(root, key) as handle:
                value, _ = winreg.QueryValueEx(handle, name)
            if isinstance(value, str) and value:
                return os.path.expandvars(value)
        except OSError:
            continue
    return None


DISPATCH_PROXY_VARS = ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy")


def dispatch_proxy_setting():
    """aicross 派发设置里的 dispatchProxy：空串跟随环境变量，system 跟随系统代理，其余为代理地址。

    与引擎 startup_env.rs 同一规则；文件不存在或值不认识时按跟随环境变量。
    """
    try:
        with open(data_root() / "dispatch-settings.json", encoding="utf-8") as handle:
            value = json.load(handle).get("dispatchProxy") or ""
    except (OSError, ValueError, AttributeError):
        return ""
    value = str(value).strip()
    if value.lower() in ("", "system"):
        return value.lower()
    if "://" not in value:
        value = "http://" + value
    m = re.match(r"^(https?|socks5h?)://(\[[0-9a-f:.]+\]|[^\s:/\[\]]+):(\d{1,5})/?$", value, re.I)
    return value.rstrip("/") if m and 0 < int(m.group(3)) < 65536 else ""


UNKNOWN = object()  # 系统代理判断不了（PAC、只有 socks、读不了）：环境变量不动


def _system_proxy():
    """Windows 系统代理：开着时返回地址，关着且没有自动配置脚本时返回 None，其余返回 UNKNOWN。"""
    if os.name != "nt":
        return UNKNOWN
    import winreg

    def read(handle, name):
        try:
            return winreg.QueryValueEx(handle, name)[0]
        except OSError:
            return None
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER,
                            r"Software\Microsoft\Windows\CurrentVersion\Internet Settings") as handle:
            enabled, server, pac = read(handle, "ProxyEnable"), read(handle, "ProxyServer"), read(handle, "AutoConfigURL")
    except OSError:
        return UNKNOWN
    if isinstance(pac, str) and pac.strip():
        return UNKNOWN  # 配了自动配置脚本时 Windows 先按脚本走，手动代理只是后备
    if not enabled:
        return None
    if not isinstance(server, str) or not server.strip():
        return UNKNOWN
    if "=" in server:
        parts = dict(p.split("=", 1) for p in server.split(";") if "=" in p)
        parts = {k.strip().lower(): v.strip() for k, v in parts.items()}
        server = parts.get("https") or parts.get("http")
        if not server:
            return UNKNOWN  # 只有 socks
    server = server.strip()
    return server if "://" in server else "http://" + server


def apply_dispatch_proxy(env, setting=None, system=_system_proxy):
    """按派发代理设置改子进程环境（原地修改 env）。返回是否跟随环境变量。"""
    setting = dispatch_proxy_setting() if setting is None else setting
    if setting == "":
        return True
    key = str.upper if os.name == "nt" else str
    names = DISPATCH_PROXY_VARS[:3] if os.name == "nt" else DISPATCH_PROXY_VARS
    address = system() if setting == "system" else setting
    if address is UNKNOWN:
        return False
    for name in names:
        env.pop(key(name), None)
        if address and name.upper() != "ALL_PROXY":
            env[key(name)] = address
    return False


CLAUDE_NETWORK_KEYS = ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "NODE_EXTRA_CA_CERTS", "SSL_CERT_FILE")


def claude_settings_network_env():
    """claude 盲审带 --restricted 时不读用户设置文件：从 ~/.claude/settings.json 的 env 里只取网络相关的几项。

    只在派发代理为「跟随环境变量」时取；其余内容不读、不传。
    """
    if dispatch_proxy_setting() != "":
        return {}
    data = read_json(HOME / ".claude" / "settings.json")
    env = data.get("env") if isinstance(data, dict) else None
    if not isinstance(env, dict):
        return {}
    wanted = {k.upper() for k in CLAUDE_NETWORK_KEYS}
    return {k: v for k, v in env.items()
            if k.upper() in wanted and isinstance(v, str) and v.strip() and not _temp_proxy_cert(v)}


def child_env(extra=None, original=_registry_env):
    """派发子进程用的环境：去掉宿主注入的临时代理与证书，恢复用户原值，再叠加 extra。

    那个代理随宿主的命令存亡，还会打断 wss 与部分 HTTPS 连接。只动回环地址上、与用户原值不同的代理；
    没识别出注入时原样返回。上限：宿主换了证书文件名就认不出来。
    """
    env = dict(os.environ)
    key = str.upper if os.name == "nt" else str  # Windows 的 os.environ 复制出来键全是大写
    if any(_temp_proxy_cert(env.get(key(name))) for name in SANDBOX_CA_VARS):
        fixes = {name: original(name) for name in SANDBOX_CA_VARS if _temp_proxy_cert(env.get(key(name)))}
        fixes = {k: (None if _temp_proxy_cert(v) else v) for k, v in fixes.items()}
        git_params = env.get(key("GIT_CONFIG_PARAMETERS")) or ""
        if "proxy_cert_" in git_params.lower():
            before_git = original("GIT_CONFIG_PARAMETERS")
            fixes["GIT_CONFIG_PARAMETERS"] = None if (before_git and "proxy_cert_" in before_git.lower()) else before_git
        for name in SANDBOX_PROXY_VARS:
            value, before = env.get(key(name)), original(name)
            if value and _loopback_proxy(value) and before != value:
                fixes[name] = before
        for name, value in fixes.items():
            env.pop(key(name), None)
            if value:
                env[key(name)] = value
    apply_dispatch_proxy(env)
    env.update(extra or {})
    return env


def acp_agents():
    """ACP 工具登记表：内置的 acp-agents.json，再叠加用户的 $AICROSS_HOME/skill/acp-agents.json（同 id 覆盖）。

    每项：id、name、find（命令名，按顺序找）、args（启动 ACP 服务的参数）、vendor（可选：工具只接一家时写；
    聚合型工具不写，按模型 ID 认厂商）、login（可选：登录提示）。格式不对的项跳过。
    """
    merged = {}
    for path in (Path(ACP_REGISTRY), data_root() / "skill" / "acp-agents.json"):
        items = read_json(path) if path.is_file() else None
        for item in items if isinstance(items, list) else []:
            if not (isinstance(item, dict) and isinstance(item.get("id"), str) and slug(item["id"]) == item["id"]
                    and isinstance(item.get("find"), list) and item["find"]
                    and all(isinstance(x, str) for x in item["find"] + item.get("args", []))):
                continue
            merged[item["id"]] = item
    return list(merged.values())


def today():
    return date.today().isoformat()


def fail(msg, code=2):
    print(msg, file=sys.stderr)
    sys.exit(code)


# ---------- 探测 ----------

def find_cli(name):
    """PATH 里找不到时补试已知的安装位置（kimi、agy 常不在默认 PATH 里）。"""
    found = shutil.which(name)
    if found:
        return found
    agy_fallbacks = [HOME / ".local" / "bin" / "agy"]
    local_app_data = os.environ.get("LOCALAPPDATA", "")
    if local_app_data:
        agy_fallbacks.insert(0, Path(local_app_data) / "agy" / "bin" / "agy.exe")
    fallbacks = {
        "kimi": [HOME / ".kimi-code" / "bin" / "kimi.exe", HOME / ".kimi-code" / "bin" / "kimi"],
        "agy": agy_fallbacks,
    }
    for cand in fallbacks.get(name, []):
        if str(cand) not in ("", ".") and cand.is_file():
            return str(cand)
    return None


def run_cli(path, args, timeout=40):
    """跑一条只读命令，返回 (退出码, stdout)。任何异常都算没跑成。"""
    try:
        res = subprocess.run(
            [path] + args, capture_output=True, text=True, encoding="utf-8",
            errors="replace", timeout=timeout, stdin=subprocess.DEVNULL,
        )
        return res.returncode, res.stdout or ""
    except (OSError, subprocess.SubprocessError):
        return None, ""


def cli_version(path):
    code, out = run_cli(path, ["--version"], timeout=20)
    line = out.strip().splitlines()[0].strip() if out.strip() else ""
    return line if code == 0 else None


def model(mid, tier=None, note=None):
    entry = {"id": mid, "vendor": vendor_of(mid)}
    if tier:
        entry["tier"] = tier
    if note:
        entry["note"] = note
    return entry


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def toml_string(text, key):
    """只取顶层的一个字符串字段，不解析整份文件（配置里可能有登录凭据段）。"""
    for line in text.splitlines():
        if line.lstrip().startswith("["):
            break
        m = re.match(r'\s*%s\s*=\s*"([^"]*)"' % re.escape(key), line)
        if m:
            return m.group(1)
    return None


def probe_claude(path):
    ch = {"models": [model("haiku", "low"), model("sonnet", "mid"), model("opus", "high")],
          "source": "静态档位表（claude 不提供模型清单）"}
    cfg = read_json(HOME / ".claude" / "settings.json")
    if isinstance(cfg, dict):
        if isinstance(cfg.get("model"), str):
            ch["preferred_model"] = cfg["model"]
        env = cfg.get("env")
        if isinstance(env, dict) and "ANTHROPIC_BASE_URL" in env:
            ch["redirected"] = True
            ch["warning"] = ("~/.claude/settings.json 的 env 里写了 ANTHROPIC_BASE_URL："
                             "本机所有 claude 调用都被重定向到第三方端点，这个通道不能按 Anthropic 官方算")
    return ch


def probe_codex(path):
    cache = HOME / ".codex" / "models_cache.json"
    data = read_json(cache)
    models = []
    if isinstance(data, dict):
        for m in data.get("models") or []:
            if isinstance(m, dict) and m.get("slug") and m.get("visibility") != "hide":
                models.append(model(m["slug"], note=m.get("description")))
    ch = {"models": models,
          "source": "读:~/.codex/models_cache.json" if models else "未读到模型清单（models_cache.json 缺失）"}
    try:
        pref = toml_string((HOME / ".codex" / "config.toml").read_text(encoding="utf-8", errors="replace"), "model")
    except OSError:
        pref = None
    if pref:
        ch["preferred_model"] = pref
    return ch


def probe_kimi(path):
    cfg = HOME / ".kimi-code" / "config.toml"
    models, pref = [], None
    try:
        text = cfg.read_text(encoding="utf-8", errors="replace")
    except OSError:
        text = ""
    current = None
    for line in text.splitlines():
        head = re.match(r'\s*\[models\."([^"]+)"\]', line)
        if head:
            current = model(head.group(1))
            current["vendor"] = "Moonshot"
            models.append(current)
            continue
        if line.lstrip().startswith("["):
            current = None
            continue
        if current is not None:
            m = re.match(r'\s*display_name\s*=\s*"([^"]*)"', line)
            if m:
                current["note"] = m.group(1)
    pref = toml_string(text, "default_model")
    ch = {"models": models,
          "source": "读:~/.kimi-code/config.toml [models]" if models else "未读到模型清单（config.toml 缺失）"}
    if pref:
        ch["preferred_model"] = pref
    return ch


def probe_agy(path):
    code, out = run_cli(path, ["models"])
    models = []
    for line in out.splitlines():
        parts = line.split("\t")
        if len(parts) >= 2 and parts[0].strip() and " " not in parts[0].strip():
            models.append(model(parts[0].strip(), note=parts[1].strip()))
    return {"models": models,
            "source": "读:agy models" if models else "未读到模型清单（agy models 没有输出，可能未登录）"}


def probe_pi(path):
    """pi 是壳：每个已登录的 provider 各算一个通道。--list-models 只列已鉴权的。"""
    code, out = run_cli(path, ["--list-models"])
    providers, in_table = {}, False
    name = re.compile(r"^[A-Za-z0-9][\w.\[\]-]*$")
    for line in out.splitlines():
        cols = line.split()
        if cols[:2] == ["provider", "model"]:  # 表头之前的输出（告警等）不算
            in_table = True
        elif in_table and len(cols) >= 4 and name.match(cols[0]) and name.match(cols[1]):
            providers.setdefault(cols[0], []).append(model(cols[1]))
    return providers


def probe_cc_switch():
    """经 cc_switch 只读桥拿 provider 清单。只收能直接派发的：Anthropic 兼容端点且已存 key。"""
    if not os.path.exists(cc_switch.DB):
        return []
    try:
        con = cc_switch._conn()
        provs = cc_switch._providers(con)
        con.close()
    except Exception:
        return []
    out = []
    for p in provs:
        if p["app_type"] != "claude" or not (p["has_token"] and p["endpoint"]):
            continue
        tiers = {"haiku": "low", "sonnet": "mid", "opus": "high"}
        seen, models = set(), []
        for alias, tier in tiers.items():
            mid = p["tier_models"].get(alias)
            if mid and mid not in seen:
                seen.add(mid)
                models.append(model(mid, tier))
        out.append({
            "id": "cc-switch:" + p["name"], "kind": "cc-switch", "installed": True,
            "endpoint": p["endpoint"], "models": models,
            "source": "读:cc_switch.py list",
        })
    return out


def probe_acp(agent, path):
    """开一个空会话读模型清单。读不到（未登录、参数不对）时通道照列，模型清单为空并写明原因。"""
    ch = {"id": "acp:" + agent["id"], "kind": "acp", "installed": True, "path": path,
          "args": list(agent.get("args", [])), "name": agent.get("name") or agent["id"], "isolation": "partial"}
    work = data_root() / "scratch" / "acp-probe" / agent["id"]
    try:
        work.mkdir(parents=True, exist_ok=True)
        ids, current = acp_client.list_models([path] + ch["args"], str(work),
                                              env=child_env({"AI_CROSS_PEER": "1"}))
    except (OSError, acp_client.AcpError) as e:
        login = f"；登录：{agent['login']}" if agent.get("login") and getattr(e, "kind", "") == "auth" else ""
        ch.update(models=[], source=f"未读到模型清单（ACP：{str(e)[:160]}）{login}")
        return ch
    vendor = canon_vendor(agent.get("vendor"))
    models = []
    for mid in ids:
        m = model(mid)
        if vendor:
            m["vendor"] = vendor
        models.append(m)
    ch.update(models=models, source="读:ACP session/new" if models else "ACP 会话没有列出模型（用它的默认模型）")
    if current:
        ch["preferred_model"] = current
        if not models:  # 不列清单的工具：把当前模型当唯一可选项
            m = model(current)
            if vendor:
                m["vendor"] = vendor
            ch["models"] = [m]
    return ch


def detect():
    probes = {"claude": probe_claude, "codex": probe_codex, "kimi": probe_kimi, "agy": probe_agy}
    names = list(probes) + ["pi"] + list(EXTRA_CLIS)
    paths = {n: find_cli(n) for n in names}
    agents = acp_agents()
    acp_paths = {a["id"]: next((p for p in map(find_cli, a["find"]) if p), None) for a in agents}
    with ThreadPoolExecutor(max_workers=8) as pool:  # 各家互不依赖，并行跑省等待
        version_jobs = {n: pool.submit(cli_version, paths[n]) for n in names if paths[n]}
        probe_jobs = {n: pool.submit(probe, paths[n]) for n, probe in probes.items() if paths[n]}
        pi_job = pool.submit(probe_pi, paths["pi"]) if paths["pi"] else None
        acp_jobs = {a["id"]: pool.submit(probe_acp, a, acp_paths[a["id"]]) for a in agents if acp_paths[a["id"]]}
        versions = {n: (version_jobs[n].result() if n in version_jobs else None) for n in names}
        probed = {n: job.result() for n, job in probe_jobs.items()}
        providers = pi_job.result() if pi_job else {}
        acp_channels = [acp_jobs[a["id"]].result() for a in agents if a["id"] in acp_jobs]

    channels, not_found = [], []
    for name in probes:
        if not paths[name]:
            not_found.append(name)
            continue
        ch = {"id": name, "kind": "cli", "installed": True, "path": paths[name], "version": versions[name]}
        ch.update(probed[name])
        ch["isolation"] = blind_isolation(name, paths[name], versions[name])
        channels.append(ch)

    if paths["pi"]:
        for prov, models in providers.items():
            channels.append({
                "id": "pi:" + prov, "kind": "pi", "installed": True, "path": paths["pi"],
                "version": versions["pi"], "models": models, "source": "读:pi --list-models",
                "isolation": "full",
            })
        if not providers:
            channels.append({
                "id": "pi", "kind": "pi", "installed": True, "path": paths["pi"], "version": versions["pi"],
                "models": [], "source": "pi --list-models 没有列出任何已登录的 provider", "isolation": "full",
            })
    else:
        not_found.append("pi")

    for ch in probe_cc_switch():
        ch["isolation"] = "partial"
        if not paths["claude"]:
            ch["warning"] = "经 cc_switch.py 派发要用 claude CLI 作载体，本机没有找到 claude"
        channels.append(ch)

    channels.extend(acp_channels)
    not_found.extend("acp:" + a["id"] for a in agents if not acp_paths[a["id"]])

    other = []
    for name in EXTRA_CLIS:
        if paths[name]:
            other.append({"id": name, "path": paths[name], "version": versions[name]})
        else:
            not_found.append(name)

    return {
        "generated_at": datetime.now().astimezone().isoformat(timespec="seconds"),
        "channels": channels,
        "other_clis": other,
        "not_found": not_found,
        "manifest": str(manifest_path()),
        "manifest_exists": manifest_path().exists(),
    }


def vendors_line(models):
    vendors = []
    for m in models:
        v = m.get("vendor") or "未识别"
        if v not in vendors:
            vendors.append(v)
    return "、".join(vendors) if vendors else "—"


def print_detect(result):
    print("本机模型入口（只读探测，未发模型请求，未读取密钥）\n")
    for ch in result["channels"]:
        ver = f"  {ch['version']}" if ch.get("version") else ""
        print(f"[{ch['id']}]{ver}")
        print(f"    厂商：{vendors_line(ch['models'])} ｜ 模型 {len(ch['models'])} 个 ｜ {ch['source']}")
        if ch.get("preferred_model"):
            print(f"    当前默认模型：{ch['preferred_model']}")
        if ch.get("warning"):
            print(f"    注意：{ch['warning']}")
    if result["other_clis"]:
        print("\n已装但没有可读的模型清单：" + "、".join(c["id"] for c in result["other_clis"]))
    if result["not_found"]:
        print("未找到：" + "、".join(result["not_found"]))
    state = "已存在" if result["manifest_exists"] else "尚未建立"
    print(f"\nmanifest：{result['manifest']}（{state}）")


# ---------- manifest ----------

def load_manifest(required=True):
    path = manifest_path()
    if not path.exists():
        if required:
            fail(f"还没有 manifest（{path}）。先跑 inventory.py detect，用户确认后再 save。", 3)
        return {"schema": SCHEMA, "entries": [], "roles": {"reviewer_first": [], "executor": None}, "notes": []}
    data = read_json(path)
    if not isinstance(data, dict) or not isinstance(data.get("entries"), list):
        fail(f"manifest 读不出来或格式不对：{path}。修好或删掉它后重新盘点。", 2)
    data.setdefault("roles", {})
    data["roles"].setdefault("reviewer_first", [])
    data["roles"].setdefault("executor", None)
    data.setdefault("notes", [])
    return data


def write_manifest(data):
    path = manifest_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    data["schema"] = SCHEMA
    data["updated"] = today()
    tmp = path.with_suffix(f".json.{os.getpid()}.tmp")  # 带进程号：两条命令同时写时不互相移走临时文件
    with open(tmp, "w", encoding="utf-8", newline="\n") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.write("\n")
    os.replace(tmp, path)


@contextmanager
def manifest_lock(wait=30):
    """读、改、写 manifest 期间独占，两条命令同时收尾时不盖掉对方的更新。
    上限：等 wait 秒仍拿不到锁就不加锁照常写，那一次仍可能丢更新。"""
    path = manifest_path().with_suffix(".lock")
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, held, deadline = open(path, "a+"), False, time.monotonic() + wait
    while not held:
        try:
            if os.name == "nt":
                import msvcrt
                handle.seek(0)
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            held = True
        except OSError:
            if time.monotonic() >= deadline:
                break
            time.sleep(0.1)
    try:
        yield
    finally:
        if held:
            if os.name == "nt":
                handle.seek(0)
                msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
            else:
                fcntl.flock(handle.fileno(), fcntl.LOCK_UN)
        handle.close()


def update_manifest(change):
    """在锁内重新读 manifest、改、写回。change 收到最新的 data。"""
    with manifest_lock():
        data = load_manifest()
        change(data)
        write_manifest(data)


def find_entry(data, entry_id):
    for e in data["entries"]:
        if e["id"] == entry_id:
            return e
    known = "、".join(e["id"] for e in data["entries"]) or "（空）"
    fail(f"manifest 里没有条目「{entry_id}」。现有：{known}")


def slug(text):
    """条目名只留小写字母、数字、点和连字符，在任何 shell 里都不用加引号。"""
    return re.sub(r"[^a-z0-9.]+", "-", text.lower()).strip("-.")


def build_entry(item, channels):
    """把方案里的一项核对成 manifest 条目。模型 ID 必须出自探测到的清单。"""
    channel = item.get("channel")
    tiers = item.get("tiers")
    if not channel or not isinstance(tiers, dict) or not tiers:
        fail(f"方案条目缺 channel 或 tiers：{json.dumps(item, ensure_ascii=False)}")
    bad = [t for t in tiers if t not in TIERS]
    if bad:
        fail(f"{channel}：档位只能是 low / mid / high，收到 {bad}")
    billing = item.get("billing", "unknown")
    if billing not in BILLING:
        fail(f"{channel}：billing 只能是 subscription / per-call / unknown，收到 {billing}")

    declared = channel.startswith("manual:")
    entry = {"channel": channel, "billing": billing}
    if declared:
        if not item.get("vendor"):
            fail(f"{channel}：手工申报的通道必须写 vendor")
        entry.update(kind="manual", isolation="partial", source=f"申报({today()})")
        vendors, unknown = set(), []
    else:
        ch = channels.get(channel)
        if not ch:
            fail(f"本机没有探测到通道「{channel}」。可用：{'、'.join(channels) or '（无）'}；"
                 f"探测不到的入口用 manual:<名字> 申报。")
        known = {m["id"]: m for m in ch["models"]}
        missing = [mid for mid in tiers.values() if mid not in known]
        if missing:
            fail(f"{channel}：模型 {missing} 不在它的清单里（{ch['source']}）。"
                 f"清单：{'、'.join(known) or '（空）'}")
        entry.update(kind=ch["kind"], isolation=ch.get("isolation", "partial"), source=ch["source"])
        for key in ("path", "version", "endpoint", "args"):
            if ch.get(key):
                entry[key] = ch[key]
        vendors = {known[mid]["vendor"] for mid in tiers.values()} - {None}
        unknown = [mid for mid in tiers.values() if not known[mid]["vendor"]]
        entry["seen_models"] = sorted(known)  # diff 的比对基线

    vendor = canon_vendor(item.get("vendor"))
    if not declared and ch.get("redirected"):
        if not vendor:
            fail(f"{channel}：本机的 claude 调用被重定向到第三方端点，不能按模型名认定厂商。"
                 f"在方案里写明这个端点实际是哪家的 vendor。")
        vendors = set()  # 模型名只是别名，不拿它和写明的厂商比对
    if not vendor:
        if unknown or len(vendors) != 1:
            fail(f"{channel}：认不出厂商的模型 {unknown or '无'}，已认出的厂商 {sorted(vendors) or '无'}。"
                 f"一个条目只放一家厂商的模型；认不出时在方案里写明 vendor。")
        vendor = vendors.pop()
    elif vendors - {vendor} and not item.get("vendor_confirmed"):
        fail(f"{channel}：方案写的厂商是 {vendor}，但模型 ID 看起来属于 {sorted(vendors)}。"
             f"确认无误就在该条目加 \"vendor_confirmed\": true。")
    entry["vendor"] = vendor
    entry["tiers"] = {t: tiers[t] for t in TIERS if t in tiers}
    entry["id"] = slug(item.get("id") or f"{channel}.{vendor}")
    if not entry["id"]:
        fail(f"{channel}：条目名「{item.get('id')}」里没有可用的字符，只能用小写字母、数字、点和连字符。")
    entry["smoke"] = {"status": "untested", "date": None}
    for key in ("billing_source", "note"):  # billing_source：额度算在哪份订阅上，同源的一起熔断
        if item.get(key):
            entry[key] = item[key]
    return entry


def reviewer_order(data):
    """审查顺序：用户点名排前的在先；其余订阅内的先于按次计费的，盲审隔离完整的先于部分的。"""
    ids = [e["id"] for e in data["entries"]]
    first = [i for i in data["roles"]["reviewer_first"] if i in ids]
    ranked = sorted(
        (pair for pair in enumerate(data["entries"]) if pair[1]["id"] not in first),
        key=lambda pair: (BILLING.index(pair[1]["billing"]),
                          0 if pair[1].get("isolation") == "full" else 1, pair[0]),
    )
    return first + [e["id"] for _, e in ranked]


def drop_dangling_roles(data):
    ids = {e["id"] for e in data["entries"]}
    data["roles"]["reviewer_first"] = [i for i in data["roles"]["reviewer_first"] if i in ids]
    executor = data["roles"].get("executor")
    if executor and (executor.get("entry") not in ids):
        data["roles"]["executor"] = None


def cmd_save(args):
    plan = read_json(args.plan)
    if not isinstance(plan, dict) or not isinstance(plan.get("entries"), list) or not plan["entries"]:
        fail(f"方案文件读不出来或没有 entries：{args.plan}")
    channels = {ch["id"]: ch for ch in detect()["channels"]}
    data = load_manifest(required=False)
    if args.replace:
        data["entries"] = []
    old = {e["id"]: e for e in data["entries"]}
    new_ids = []
    for item in plan["entries"]:
        entry = build_entry(item, channels)
        if entry["id"] in new_ids:
            fail(f"方案里有两个条目都叫「{entry['id']}」。同一通道同一厂商只留一条，或用 id 字段区分。")
        prev = old.get(entry["id"])
        if prev and prev.get("tiers") == entry["tiers"]:
            entry["smoke"] = prev.get("smoke", entry["smoke"])  # 模型没变，冒烟记录沿用
        for key in ("billing_source", "note"):
            if prev and prev.get(key) and key not in entry:
                entry[key] = prev[key]
        old[entry["id"]] = entry
        new_ids.append(entry["id"])
    data["entries"] = list(old.values())
    data["seen_channels"] = sorted(channels)  # 拟方案时用户看过全部通道，没选的不再算新通道
    data["checked"] = today()
    drop_dangling_roles(data)
    write_manifest(data)
    print(f"已写入 {manifest_path()}：{len(new_ids)} 个条目（共 {len(data['entries'])} 个）。")
    print_manifest(data)


def stale_days(entry):
    d = (entry.get("smoke") or {}).get("date")
    if not d:
        return None
    try:
        return (date.today() - date.fromisoformat(d)).days
    except ValueError:
        return None


def smoke_text(entry):
    smoke = entry.get("smoke") or {}
    status = smoke.get("status", "untested")
    if status == "untested":
        return "未冒烟"
    days = stale_days(entry)
    text = ("通过 " if status == "ok" else "失败 ") + (smoke.get("date") or "")
    if status == "fail" and smoke.get("reason"):
        text += f"（{smoke['reason']}）"
    if status == "ok" and days is not None and days > STALE_DAYS:
        text += f"，已过 {days} 天，派发前先冒烟"
    return text


def print_manifest(data):
    billing_text = {"subscription": "订阅内", "per-call": "按次计费", "unknown": "计费未标"}
    print(f"\n能力清单（更新于 {data.get('updated', '—')}）\n")
    for e in data["entries"]:
        tiers = " / ".join(f"{t}={e['tiers'][t]}" for t in TIERS if t in e["tiers"])
        print(f"[{e['id']}]  {e['vendor']} ｜ {billing_text[e['billing']]} ｜ 盲审隔离"
              f"{'完整' if e.get('isolation') == 'full' else '部分'} ｜ {smoke_text(e)}")
        quota = f" ｜ 额度归属 {e['billing_source']}" if e.get("billing_source") else ""
        print(f"    {tiers} ｜ 来源 {e['source']}{quota}")
        if e.get("note"):
            print(f"    备注：{e['note']}")
    vendors = sorted({e["vendor"] for e in data["entries"]})
    cross = "可用" if len(vendors) >= 2 else "不可用（只有一家厂商，同厂商复查只算复核）"
    print(f"\n厂商 {len(vendors)} 家：{'、'.join(vendors) or '—'} ｜ 交叉验证{cross}")
    print("默认审查顺序：" + (" → ".join(reviewer_order(data)) or "—"))
    late = [e["id"] for e in data["entries"] if recently_failed(e)]
    if late:
        print("近一天派发没有结果、选审查者时排到后面：" + "、".join(late))
    executor = data["roles"].get("executor")
    print("默认执行者：" + (f"{executor['entry']}（{executor['tier']} 档）" if executor else "未设，按路由表"))
    for note in data["notes"]:
        print(f"备注（{note.get('date', '')}）：{note.get('text', '')}")
    reminder = check_reminder(data)
    if reminder:
        print(reminder)


def cmd_show(args):
    data = load_manifest()
    if args.human:
        print_manifest(data)
        return
    for e in data["entries"]:
        e["stale"] = (stale_days(e) or 0) > STALE_DAYS
    data["reviewer_order"] = reviewer_order(data)
    reminder = check_reminder(data)
    if reminder:
        data["check_reminder"] = reminder
    print(json.dumps(data, ensure_ascii=False, indent=2))


# ---------- 新模型检查 ----------

def check_reminder(data):
    """距上次比对清单太久时返回一句提示。只看日期，不在这里探测，免得拖慢每次派发。"""
    try:
        days = (date.today() - date.fromisoformat(data["checked"])).days
    except (KeyError, TypeError, ValueError):
        days = None
    if days is not None and days <= CHECK_DAYS:
        return None
    since = f"已 {days} 天没检查新模型" if days is not None else "还没检查过新模型"
    return f"{since}：跑 inventory.py diff --human 看各通道有没有新模型。"


def compare(data, channels):
    """manifest 与实读清单比对。没有基线的条目与通道就地补上基线（不算新出现）。"""
    changed, unread, baselined = [], [], []
    if "seen_channels" not in data:
        data["seen_channels"] = sorted(channels)
        baselined.append("通道列表")
    known_channels = {e["channel"] for e in data["entries"]} | set(data["seen_channels"])
    for e in data["entries"]:
        if e.get("kind") == "manual":
            continue
        ch = channels.get(e["channel"])
        if not ch or not ch["models"]:
            unread.append({"id": e["id"], "reason": (ch or {}).get("source") or "本机没有探测到这个通道"})
            continue
        now = {m["id"]: m for m in ch["models"]}
        if "seen_models" not in e:
            e["seen_models"] = sorted(now)
            baselined.append(e["id"])
        seen = set(e["seen_models"])
        # 同一通道可能跨厂商（如 agy 也列 Claude），只报这个条目所属厂商或认不出厂商的
        own = [m for m in now.values() if m.get("vendor") in (e["vendor"], None)]
        new = [m for m in own if m["id"] not in seen]
        gone = {t: mid for t, mid in e["tiers"].items() if mid not in now}
        if new or gone:
            row = {"id": e["id"], "channel": e["channel"], "tiers": e["tiers"], "new": new, "gone": gone}
            if gone:  # 档位断了要当场能换：列出同厂商的现有模型
                in_use = set(e["tiers"].values())
                row["candidates"] = [m["id"] for m in own if m["id"] not in in_use]
            changed.append(row)
    new_channels = [{"id": cid, "models": [m["id"] for m in ch["models"]], "vendors": vendors_line(ch["models"])}
                    for cid, ch in channels.items() if cid not in known_channels and ch["models"]]
    return {"changed": changed, "new_channels": new_channels, "unread": unread, "baselined": baselined}


def print_diff(report):
    print("新模型检查（实读各通道清单，与上次确认时比对）\n")
    for row in report["changed"]:
        tiers = " / ".join(f"{t}={row['tiers'][t]}" for t in TIERS if t in row["tiers"])
        print(f"[{row['id']}]  现用 {tiers}")
        for m in row["new"]:
            hint = f"（cc-switch 现映射到 {m['tier']} 档）" if m.get("tier") else ""
            note = f"  {m['note']}" if m.get("note") else ""
            print(f"    新出现：{m['id']}{hint}{note}")
        for t, mid in row["gone"].items():
            print(f"    {t} 档的 {mid} 已不在清单里，派发会失败或被静默替换")
        if row.get("candidates"):
            print("    可换：" + "、".join(row["candidates"]))
    for ch in report["new_channels"]:
        print(f"未纳入的通道：[{ch['id']}]  {len(ch['models'])} 个模型，厂商 {ch['vendors']}")
    for row in report["unread"]:
        print(f"读不到清单、未比对：{row['id']}（{row['reason']}）")
    if report["baselined"]:
        print("首次记下模型清单，下次起比对：" + "、".join(report["baselined"]))
    if not (report["changed"] or report["new_channels"]):
        print("读到的通道里没有新模型，档位里的模型都还在。" if report["unread"] else "没有新模型，档位里的模型都还在。")
        return
    print("\n换档：inventory.py set --tier <条目>:<low|mid|high>=<模型ID>（换后冒烟记录清空，派发前先冒烟）")
    print("不换：inventory.py set --ack <条目或通道>（或 all），以后不再提示")
    if report["new_channels"]:
        print("纳入新通道：按 setup.md 第 2–3 步拟方案后 save")


def cmd_diff(args):
    data = load_manifest()
    current = {ch["id"]: ch for ch in detect()["channels"]}
    report = compare(data, current)
    # 盲审隔离能做到哪一步跟着本机装的版本走（kimi、codex 升级后从部分变完整），这里顺带刷新
    report["isolation"] = []
    for entry in data["entries"]:
        now = (current.get(entry.get("channel")) or {}).get("isolation")
        if entry.get("kind") != "manual" and now and now != entry.get("isolation"):
            report["isolation"].append({"id": entry["id"], "from": entry.get("isolation"), "to": now})
            entry["isolation"] = now
    data["checked"] = today()
    write_manifest(data)
    if args.human:
        for row in report["isolation"]:
            print(f"[{row['id']}]  盲审隔离：{'完整' if row['to'] == 'full' else '部分'}（原为{'完整' if row['from'] == 'full' else '部分'}）")
        print_diff(report)
    else:
        print(json.dumps(report, ensure_ascii=False, indent=2))


def describe(entry, tier):
    """按要的档位取模型；该档没配时往下找最近的一档。"""
    order = TIERS[: TIERS.index(tier) + 1][::-1] + TIERS[TIERS.index(tier) + 1:]
    used = next(t for t in order if t in entry["tiers"])
    out = {k: entry[k] for k in ("id", "channel", "kind", "vendor", "billing", "isolation") if k in entry}
    out.update(tier=used, model=entry["tiers"][used], smoke=smoke_text(entry))
    for key in ("path", "endpoint", "billing_source", "version", "args"):
        if entry.get(key):
            out[key] = entry[key]
    return out


def _agy_model_is_custom(cfg, model):
    custom = (cfg or {}).get("customModelsConfig")
    target = model.strip().lower()
    if isinstance(custom, dict):
        if any(str(k).strip().lower() == target for k in custom.keys()):
            return True
        entries = custom.values()
    elif isinstance(custom, list):
        entries = custom
    else:
        return False
    for entry in entries:
        if isinstance(entry, dict) and any(
            isinstance(entry.get(k), str) and entry[k].strip().lower() == target
            for k in ("id", "model", "name", "alias", "displayName")
        ):
            return True
    return False


def _infer_agy_host_vendor(notes):
    cfg = read_json(Path.home() / ".gemini" / "antigravity-cli" / "settings.json") or {}
    model = str(cfg.get("model") or "").strip()
    if not model:
        notes.append("Antigravity 未设默认模型，底层厂商按不确定处理。")
        return None
    lowered = model.lower()
    if "orchestrator" in lowered:
        notes.append(f"Antigravity 默认模型 {model} 可混用多厂商模型，底层厂商按不确定处理。")
        return None
    if _agy_model_is_custom(cfg, model):
        notes.append(f"Antigravity 默认模型 {model} 来自自定义模型配置，底层厂商按不确定处理。")
        return None
    base = lowered
    for suffix in ("-xhigh", "-high", "-medium", "-low", "-max"):
        if base.endswith(suffix) and len(base) > len(suffix):
            base = base[:-len(suffix)]
            break
    if "gemini" in lowered or base in ("neon", "carbon", "helium", "hydrogen", "argon"):
        return "Google"
    if "claude" in lowered or base in ("opus", "sonnet", "haiku"):
        return "Anthropic"
    notes.append(f"Antigravity 默认模型 {model} 厂商未识别，按不确定处理。")
    return None


def host_vendor_of(host, notes):
    key = host.strip().lower()
    if key in ("agy", "antigravity"):
        return _infer_agy_host_vendor(notes)
    vendor = HOST_VENDOR.get(key)
    if vendor == "Anthropic" and os.environ.get("ANTHROPIC_BASE_URL"):
        notes.append("当前会话设了 ANTHROPIC_BASE_URL，宿主走的是第三方端点，不按 Anthropic 算。")
        return None
    return vendor


def choose_reviewers(data, host, author=None, n=None, tier=None):
    """按 manifest 选审查者。返回 pick 子命令输出的那个结构，dispatch.py 也用它。"""
    entries = {e["id"]: e for e in data["entries"]}
    notes = []
    host_vendor = host_vendor_of(host, notes)
    no_author = (author or "").strip().lower() in ("none", "无")  # 被审材料不出自任何一家（如演示代码）
    explicit_author = None if no_author else canon_vendor(author)
    author = None if no_author else (explicit_author or host_vendor)
    if author:
        notes.append(f"被审产出的厂商按 {author} 算，同厂商的条目不选。")
    elif no_author:
        notes.append("没有要回避的厂商，按顺序选不同厂商。")
    else:
        notes.append(f"宿主「{host}」的底层模型不确定，不把它算作交叉验证的一方，改选两家外部厂商互审。")
    if n is not None and n < 1:
        fail("--n 至少是 1。")
    count = n or (1 if author else 2)

    picked, seen, skipped = [], set(), []
    order = reviewer_order(data)
    # 上次派发没结果的排到后面，成功一次即恢复；原因是额度用尽时，算在同一份订阅上的条目一起排后
    dry = {entries[i].get("billing_source") for i in order
           if recently_failed(entries[i]) and entries[i]["last_failure"].get("quota")} - {None, ""}
    late = [i for i in order if recently_failed(entries[i]) or entries[i].get("billing_source") in dry]
    for entry_id in [i for i in order if i not in late] + late:
        entry = entries[entry_id]
        if entry["vendor"] == author or entry["vendor"] in seen:
            continue
        if (entry.get("smoke") or {}).get("status") == "fail":
            skipped.append(entry_id)
            continue
        picked.append(describe(entry, tier or "high"))
        seen.add(entry["vendor"])
        if len(picked) == count:
            break

    if skipped:
        notes.append("冒烟失败的条目已跳过：" + "、".join(skipped))
    behind = [i for i in late if i not in skipped and entries[i]["vendor"] != author]
    if behind:
        notes.append("上次派发没有结果（或同一份订阅的额度用尽）、已排到后面：" + "、".join(behind))
    if explicit_author and host_vendor and host_vendor != explicit_author:
        notes.append(f"宿主自己（{host_vendor}）与被审产出不同厂商，也可以充当一方。")
    if any(p["billing"] == "per-call" for p in picked):
        notes.append("选中的条目里有按次计费的，派发前向用户说明。")
    if len(picked) < count:
        notes.append(f"需要 {count} 家不同厂商，manifest 里只凑得出 {len(picked)} 家。"
                     + ("交叉验证不可用，同厂商复查只算复核。" if not picked else ""))
    reminder = check_reminder(data)
    if reminder:
        notes.append(reminder)
    return {"role": "reviewer", "host": host, "author_vendor": author, "picked": picked, "notes": notes}


def mark_smoke(data, entry_id, status, reason=None):
    entry = find_entry(data, entry_id)
    entry["smoke"] = {"status": status, "date": today()}
    if reason:
        entry["smoke"]["reason"] = reason
    if status == "ok":
        entry.pop("last_failure", None)


FAILURE_DAYS = 1  # 派发没结果后，这么多天内选人时排到后面
QUOTA_SIGNS = re.compile(r"(?i)\b429\b|usage limit|limit reached|quota|rate.?limit|额度|限额")


def mark_failure(data, entry_id, reason):
    """一次派发超时或出错：不算冒烟失败（可能只是额度或网络），只在选人时暂时排后。"""
    find_entry(data, entry_id)["last_failure"] = {"date": today(), "reason": (reason or "")[:100],
                                                   "quota": bool(QUOTA_SIGNS.search(reason or ""))}


def recently_failed(entry):
    try:
        days = (date.today() - date.fromisoformat((entry.get("last_failure") or {})["date"])).days
    except (KeyError, TypeError, ValueError):
        return False
    return days <= FAILURE_DAYS


def cmd_pick(args):
    data = load_manifest()
    if args.role == "executor":
        notes = []
        host_vendor_of(args.host, notes)
        entries = {e["id"]: e for e in data["entries"]}
        executor = data["roles"].get("executor")
        entry = entries.get(executor["entry"]) if executor else None
        if not entry:
            print(json.dumps({"role": "executor", "picked": [],
                              "notes": ["没有设默认执行者，按 rules.md 的路由表选。"]}, ensure_ascii=False, indent=2))
            return
        reminder = check_reminder(data)
        if reminder:
            notes.append(reminder)
        print(json.dumps({"role": "executor", "picked": [describe(entry, args.tier or executor["tier"])],
                          "notes": notes}, ensure_ascii=False, indent=2))
        return

    result = choose_reviewers(data, args.host, args.author, args.n, args.tier)
    print(json.dumps(result, ensure_ascii=False, indent=2))
    if not result["picked"]:
        sys.exit(1)


def split_pair(text, flag):
    if "=" not in text:
        fail(f"{flag} 的写法是 条目=值，收到 {text}")
    key, value = text.split("=", 1)
    return key.strip(), value.strip()


def cmd_set(args):
    data = load_manifest()
    done = []
    for item in args.smoke or []:
        entry_id, value = split_pair(item, "--smoke")
        status, _, reason = value.partition(":")
        if status not in ("ok", "fail"):
            fail(f"--smoke 的值只能是 ok 或 fail[:原因]，收到 {value}")
        mark_smoke(data, entry_id, status, reason)
        done.append(f"{entry_id} 冒烟记为{'通过' if status == 'ok' else '失败'}")
    for item in args.billing or []:
        entry_id, value = split_pair(item, "--billing")
        if value not in BILLING:
            fail(f"--billing 的值只能是 subscription / per-call / unknown，收到 {value}")
        find_entry(data, entry_id)["billing"] = value
        done.append(f"{entry_id} 计费记为 {value}")
    if args.remove:
        for entry_id in args.remove:
            find_entry(data, entry_id)
            data["entries"] = [e for e in data["entries"] if e["id"] != entry_id]
            done.append(f"已移除 {entry_id}")
        drop_dangling_roles(data)
    if args.reviewers is not None:
        first = [i.strip() for i in args.reviewers.split(",") if i.strip()]
        for entry_id in first:
            find_entry(data, entry_id)
        data["roles"]["reviewer_first"] = first
        done.append("默认审查顺序：" + " → ".join(reviewer_order(data)))
    if args.executor is not None:
        if args.executor == "":
            data["roles"]["executor"] = None
            done.append("默认执行者已清除")
        else:
            entry_id, _, tier = args.executor.partition(":")
            entry = find_entry(data, entry_id)
            tier = tier or next(t for t in TIERS if t in entry["tiers"])
            if tier not in TIERS:
                fail(f"档位只能是 low / mid / high，收到 {tier}")
            if tier not in entry["tiers"]:
                fail(f"{entry_id} 没有 {tier} 档，已配：{'、'.join(entry['tiers'])}")
            data["roles"]["executor"] = {"entry": entry_id, "tier": tier}
            done.append(f"默认执行者：{entry_id}（{tier} 档）")
    if args.note:
        data["notes"].append({"date": today(), "text": args.note})
        done.append("已记备注")
    live = None  # 实读清单，--tier / --ack 用到时才探测
    for item in args.tier or []:
        key, mid = split_pair(item, "--tier")
        entry_id, _, tier = key.partition(":")
        if tier not in TIERS:
            fail(f"--tier 的写法是 条目:low|mid|high=模型ID，收到 {item}")
        entry = find_entry(data, entry_id)
        if entry.get("kind") != "manual":
            live = live or {ch["id"]: ch for ch in detect()["channels"]}
            ch = live.get(entry["channel"])
            known = {m["id"]: m for m in ch["models"]} if ch else {}
            if mid not in known:
                fail(f"{entry_id}：模型 {mid} 不在 {entry['channel']} 的实读清单里。"
                     f"清单：{'、'.join(known) or '（读不到）'}")
            vendor = known[mid]["vendor"]
            if vendor and vendor != entry["vendor"]:
                fail(f"{entry_id} 是 {entry['vendor']} 的条目，{mid} 看起来属于 {vendor}。"
                     f"一个条目只放一家厂商的模型，另起条目用 save。")
            entry["seen_models"] = sorted(set(entry.get("seen_models", [])) | {mid})
        entry["tiers"][tier] = mid
        entry["tiers"] = {t: entry["tiers"][t] for t in TIERS if t in entry["tiers"]}
        entry["smoke"] = {"status": "untested", "date": None}
        done.append(f"{entry_id} 的 {tier} 档换成 {mid}，冒烟记录已清空，派发前先冒烟")
    for entry_id in args.ack or []:
        live = live or {ch["id"]: ch for ch in detect()["channels"]}
        ids = {e["id"] for e in data["entries"]}
        if entry_id == "all" or (entry_id in live and entry_id not in ids):  # 通道名：不纳入，也不再提示
            seen = set(data.get("seen_channels", [])) | (set(live) if entry_id == "all" else {entry_id})
            data["seen_channels"] = sorted(seen)
        if entry_id == "all":
            targets = [e for e in data["entries"] if e.get("kind") != "manual"]
        elif entry_id in live and entry_id not in ids:
            targets = []
        else:
            targets = [find_entry(data, entry_id)]
        for entry in targets:
            ch = live.get(entry["channel"])
            if entry.get("kind") == "manual" or not ch or not ch["models"]:
                if entry_id == "all":
                    continue
                fail(f"{entry['id']}：读不到它的模型清单，没有可确认的内容。")
            entry["seen_models"] = sorted(m["id"] for m in ch["models"])
        data["checked"] = today()
        done.append(f"{entry_id} 记为已看过")
    if not done:
        fail("没有要改的内容。可用：--smoke / --billing / --reviewers / --executor / --note / --remove"
             " / --tier / --ack")
    write_manifest(data)
    print("；".join(done) + "。")


def main():
    p = argparse.ArgumentParser(description="ai-cross 盘点：探测、保存、选人")
    sub = p.add_subparsers(dest="cmd", required=True)
    d = sub.add_parser("detect", help="只读探测本机模型入口")
    d.add_argument("--human", action="store_true", help="人类可读摘要（默认输出 JSON）")
    s = sub.add_parser("save", help="把确认过的方案写进 manifest")
    s.add_argument("--plan", required=True, help="方案 JSON 文件")
    s.add_argument("--replace", action="store_true", help="先清空旧条目")
    w = sub.add_parser("show", help="输出 manifest")
    w.add_argument("--human", action="store_true")
    f = sub.add_parser("diff", help="检查各通道有没有新模型")
    f.add_argument("--human", action="store_true")
    k = sub.add_parser("pick", help="选默认人选")
    k.add_argument("--role", required=True, choices=["reviewer", "executor"])
    k.add_argument("--host", required=True, help="当前宿主：claude-code（或 claude）/ codex / kimi / antigravity（或 agy）/ 其他名字")
    k.add_argument("--author", help="被审产出出自哪家厂商（默认是宿主厂商）；none = 不回避任何一家")
    k.add_argument("--n", type=int, help="选几家（默认 1；宿主厂商不确定或没有要回避的厂商时 2）")
    k.add_argument("--tier", choices=TIERS)
    e = sub.add_parser("set", help="改 manifest 里的单项")
    e.add_argument("--smoke", action="append", metavar="ENTRY=ok|fail[:原因]")
    e.add_argument("--billing", action="append", metavar="ENTRY=subscription|per-call")
    e.add_argument("--reviewers", metavar="A,B", help='排在最前的审查者，其余按默认规则顺延；传 "" 恢复默认')
    e.add_argument("--executor", metavar="ENTRY[:tier]", help='默认执行者；传 "" 清除')
    e.add_argument("--note")
    e.add_argument("--remove", action="append", metavar="ENTRY")
    e.add_argument("--tier", action="append", metavar="ENTRY:TIER=MODEL", help="换一个档位的模型")
    e.add_argument("--ack", action="append", metavar="ENTRY|CHANNEL|all", help="记为已看过，diff 不再提示")
    a = p.parse_args()

    for stream in (sys.stdout, sys.stderr):  # Windows 默认 GBK，中文输出统一成 UTF-8
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    if a.cmd == "detect":
        result = detect()
        if a.human:
            print_detect(result)
        else:
            print(json.dumps(result, ensure_ascii=False, indent=2))
    elif a.cmd == "show":
        cmd_show(a)
    elif a.cmd == "pick":
        cmd_pick(a)
    else:  # 会写 manifest 的三个命令
        with manifest_lock():
            {"save": cmd_save, "diff": cmd_diff}.get(a.cmd, cmd_set)(a)


if __name__ == "__main__":
    main()
