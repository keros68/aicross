#!/usr/bin/env python3
"""
ai-cross 的 cc-switch 只读桥。两种模式：

  list                    只读列出 cc-switch 里配置的 provider（endpoint / 档位→模型映射 / 是否有 key）。
                          token 一律不输出，仅给出 has_token 标志。供主 agent 建 manifest 与路由表。

  exec --provider NAME    把该 provider 的 endpoint+token 按【进程内】注入并派发一个任务。
       [--tier haiku|sonnet|opus] [--model ID] (--task "..." | --task-file PATH)
       [--tools "Read,Grep,Glob"] [--usage]
                          任务含引号/花括号/换行时务必用 --task-file，避免跨 shell 引号被拆碎。
                          --tools：只读护栏，默认 Read,Grep,Glob；纯文本任务传 "" 禁用全部工具最省。
                          --usage：额外在 stderr 打印本次 token 用量与耗时（stdout 仍只有模型回答）。
                          token 只在本脚本子进程内读取、注入子进程环境，绝不打印、绝不进主 agent 上下文。
                          仅支持 app_type=claude（Anthropic 兼容端点，载体 claude CLI）；codex/gemini 官方订阅
                          直接用其自身 CLI，不经此桥。

只读打开 db，绝不修改 cc-switch 数据，绝不使用其全局切换机制。
"""
import sqlite3, os, json, sys, subprocess, argparse, shutil
from urllib.parse import urlsplit, urlunsplit

DB = os.path.expanduser("~/.cc-switch/cc-switch.db")


def _sanitize_endpoint(url):
    """输出展示前剥离 URL 中的 user:pass@、查询参数与片段；解析失败绝不原样暴露凭据。"""
    if not url or not isinstance(url, str):
        return url
    raw = url.strip()
    if "://" not in raw:
        # 无协议头时先直接剥离查询参数、片段与 user:pass@，防止 urlsplit 把 user: 当成 scheme 泄漏密码。
        cleaned = raw.split("#", 1)[0].split("?", 1)[0]
        if "@" in cleaned:
            cleaned = cleaned.rsplit("@", 1)[-1]
        return cleaned or "[invalid-endpoint]"
    try:
        parts = urlsplit(raw)
        host = parts.hostname or ""
        if not host:
            return "[invalid-endpoint]"
        if ":" in host and not host.startswith("["):
            host = f"[{host}]"
        netloc = f"{host}:{parts.port}" if parts.port else host
        return urlunsplit((parts.scheme, netloc, parts.path, "", ""))
    except Exception:
        return "[invalid-endpoint]"

def _conn():
    if not os.path.exists(DB):
        print(json.dumps({
            "error": "未找到 cc-switch 数据库",
            "path": DB,
            "hint": "本机可能没装 cc-switch。这不影响使用——回退到手动申报即可（见 setup.md 第 1 步）。",
        }, ensure_ascii=False))
        sys.exit(2)
    con = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    return con

def _table_columns(con, table):
    try:
        return {r["name"] for r in con.execute(f"PRAGMA table_info({table})")}
    except Exception:
        return set()


def _parse_meta(raw):
    if not raw:
        return {}
    try:
        parsed = json.loads(raw)
        return parsed if isinstance(parsed, dict) else {}
    except Exception:
        return {}


def _direct_usability(app_type, meta, has_token, endpoint):
    """判定该条目能否通过本桥按进程环境变量直连 claude -p。
    向后兼容旧库：meta 或 apiFormat 缺失/为空时按原生 Anthropic 直连放行。"""
    if app_type != "claude":
        return False, f"app_type={app_type} 仅支持 claude/Anthropic 端点"
    auth_binding = meta.get("authBinding") if isinstance(meta.get("authBinding"), dict) else {}
    auth_source = (auth_binding.get("source") or "").strip().lower()
    if auth_source == "managed_account":
        return False, "该条目为托管 OAuth（managed_account），需走原生客户端或代理，不经此桥直连"
    api_format = (meta.get("apiFormat") or "").strip().lower()
    if api_format and api_format != "anthropic":
        return False, f"该条目协议为 {api_format}（非原生 anthropic），需经代理转换，不经此桥直连"
    if not (has_token and endpoint):
        return False, "缺少 endpoint 或 token"
    return True, ""


def _api_key_field(meta):
    field = (meta.get("apiKeyField") or "").strip()
    if field == "ANTHROPIC_API_KEY":
        return "ANTHROPIC_API_KEY"
    return "ANTHROPIC_AUTH_TOKEN"


def _providers(con):
    ep = {}
    ep_cols = _table_columns(con, "provider_endpoints")
    has_ep_app = "app_type" in ep_cols
    if ep_cols:
        query = ("SELECT provider_id, app_type, url FROM provider_endpoints"
                 if has_ep_app else "SELECT provider_id, url FROM provider_endpoints")
        for r in con.execute(query):
            key = (r["provider_id"], r["app_type"]) if has_ep_app else (r["provider_id"], None)
            ep.setdefault(key, []).append(r["url"])
    prov_cols = _table_columns(con, "providers")
    has_meta = "meta" in prov_cols
    select_sql = ("SELECT id, app_type, name, category, settings_config, meta FROM providers"
                  if has_meta else "SELECT id, app_type, name, category, settings_config FROM providers")
    out = []
    for r in con.execute(select_sql):
        try:
            cfg = json.loads(r["settings_config"])
        except Exception:
            cfg = {}
        env = cfg.get("env", {}) if isinstance(cfg, dict) else {}
        meta = _parse_meta(r["meta"]) if has_meta else {}
        tier = {
            "haiku": env.get("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
            "sonnet": env.get("ANTHROPIC_DEFAULT_SONNET_MODEL"),
            "opus": env.get("ANTHROPIC_DEFAULT_OPUS_MODEL"),
        }
        extra_models = [
            m for m in (
                env.get("ANTHROPIC_DEFAULT_FABLE_MODEL"),
                env.get("CLAUDE_CODE_SUBAGENT_MODEL"),
                env.get("ANTHROPIC_MODEL"),
            ) if m and str(m).strip()
        ]
        ep_list = ep.get((r["id"], r["app_type"])) if has_ep_app else ep.get((r["id"], None))
        endpoint = env.get("ANTHROPIC_BASE_URL") or ((ep_list or [None])[0])
        has_token = bool(env.get("ANTHROPIC_AUTH_TOKEN") or env.get("ANTHROPIC_API_KEY"))
        api_format = (meta.get("apiFormat") or "").strip().lower() or "anthropic"
        auth_binding = meta.get("authBinding") if isinstance(meta.get("authBinding"), dict) else {}
        auth_source = (auth_binding.get("source") or "").strip().lower() or "direct"
        key_field = _api_key_field(meta)
        direct_usable, direct_reason = _direct_usability(r["app_type"], meta, has_token, endpoint)
        out.append({
            "id": r["id"], "app_type": r["app_type"], "name": r["name"],
            "category": r["category"],
            "endpoint": _sanitize_endpoint(endpoint),
            "tier_models": {k: v for k, v in tier.items() if v},
            "extra_models": extra_models,
            "default_model": (cfg.get("model") if isinstance(cfg, dict) else None) or env.get("ANTHROPIC_MODEL"),
            "has_token": has_token,
            "api_format": api_format,
            "auth_source": auth_source,
            "api_key_field": key_field,
            "direct_usable": direct_usable,
            "direct_reason": direct_reason,
        })
    return out

def cmd_list(args):
    con = _conn()
    provs = _providers(con)
    con.close()
    # 只输出非敏感字段；token 从不出现
    if not args.human:
        print(json.dumps(provs, ensure_ascii=False, indent=2))
        return
    usable = [p for p in provs if p.get("direct_usable")]
    print(f"cc-switch 中共 {len(provs)} 个 provider，其中 {len(usable)} 个可直接派发：\n")
    for p in usable:
        tiers = " / ".join(f"{k}={v}" for k, v in p["tier_models"].items()) or "(无档位映射)"
        print(f"  [{p['app_type']}] {p['name']} (id={p['id']})")
        print(f"      端点: {p['endpoint']}")
        print(f"      档位: {tiers}")
    skipped = [p for p in provs if p not in usable]
    if skipped:
        print(f"\n跳过 {len(skipped)} 个（官方订阅入口或未填 key）：" +
              ", ".join(f"{p['name']}[{p['app_type']}]" for p in skipped))
    print("\n提示: 官方订阅(Claude/Codex/Gemini Official)走各自 CLI，不经本桥。")

def _resolve_task(args):
    if args.task_file:
        with open(args.task_file, "r", encoding="utf-8") as f:
            return f.read()
    return args.task

def cmd_exec(args):
    task = _resolve_task(args)
    if not task or not task.strip():
        print("任务为空：需提供 --task 或 --task-file", file=sys.stderr); sys.exit(7)
    con = _conn()
    prov_cols = _table_columns(con, "providers")
    has_meta = "meta" in prov_cols
    cols = "id, app_type, name, settings_config, meta" if has_meta else "id, app_type, name, settings_config"
    provider_id = getattr(args, "provider_id", None)
    rows = []
    if provider_id:
        rows = list(con.execute(
            f"SELECT {cols} FROM providers WHERE id=? AND app_type='claude'", (provider_id,)
        ))
        if not rows:
            other = list(con.execute(f"SELECT {cols} FROM providers WHERE id=?", (provider_id,)))
            if other:
                rows = [other[0]]
    else:
        rows = list(con.execute(
            f"SELECT {cols} FROM providers WHERE name=? AND app_type='claude'", (args.provider,)
        ))
        if not rows:
            # 没找到 claude 同名条目时，回查其它 app_type 以返回明确 exit 3 提示。
            other = list(con.execute(f"SELECT {cols} FROM providers WHERE name=?", (args.provider,)))
            if other:
                rows = [other[0]]
    ep_cols = _table_columns(con, "provider_endpoints")
    ep_url = None
    if len(rows) == 1 and ep_cols:
        r0 = rows[0]
        try:
            cfg_base = json.loads(r0["settings_config"]).get("env", {}).get("ANTHROPIC_BASE_URL")
        except Exception:
            cfg_base = None
        if not cfg_base:
            if "app_type" in ep_cols:
                ep_rows = list(con.execute(
                    "SELECT url FROM provider_endpoints WHERE provider_id=? AND app_type=?",
                    (r0["id"], r0["app_type"]),
                ))
            else:
                ep_rows = list(con.execute(
                    "SELECT url FROM provider_endpoints WHERE provider_id=?",
                    (r0["id"],),
                ))
                distinct_urls = {row["url"] for row in ep_rows if row["url"]}
                if len(distinct_urls) > 1:
                    con.close()
                    print(
                        f"旧表 provider_endpoints 缺少 app_type 且 provider_id={r0['id']} 对应多条不同端点，为避免跨应用错配已拒绝猜测。",
                        file=sys.stderr,
                    )
                    sys.exit(2)
            if ep_rows:
                ep_url = ep_rows[0]["url"]
    con.close()
    label = provider_id or args.provider
    if not rows:
        print(f"未找到 provider: {label}\n"
              f"提示: 先跑 `cc_switch.py list --human` 看可用名字或 id（优先用 --provider-id）。",
              file=sys.stderr); sys.exit(2)
    if len(rows) > 1:
        ids = ", ".join(str(r["id"]) for r in rows)
        print(f"app_type=claude 下存在多条同名 provider「{args.provider}」：ids=[{ids}]。\n"
              f"提示: 为避免凭据与端点错配，请改用 --provider-id <id> 精确指定。",
              file=sys.stderr); sys.exit(2)
    row = rows[0]
    if row["app_type"] != "claude":
        print(f"app_type={row['app_type']} 暂不支持经此桥派发（仅 claude/Anthropic 端点）。\n"
              f"提示: codex/gemini 官方订阅请直接用各自 CLI，见 channels.md。",
              file=sys.stderr); sys.exit(3)
    meta = _parse_meta(row["meta"]) if has_meta else {}
    env_cfg = json.loads(row["settings_config"]).get("env", {})
    base = env_cfg.get("ANTHROPIC_BASE_URL") or ep_url
    token = env_cfg.get("ANTHROPIC_AUTH_TOKEN") or env_cfg.get("ANTHROPIC_API_KEY")
    usable, reason = _direct_usability(row["app_type"], meta, bool(token), base)
    if not usable:
        if not (base and token):
            print(f"provider「{label}」缺 endpoint 或 token（很可能是在 cc-switch 里建了条目但没填 key）。\n"
                  f"提示: 去 cc-switch 补上 API key 后重试，或走 setup.md 分支 B 手动配置。",
                  file=sys.stderr); sys.exit(4)
        print(f"provider「{label}」不支持直连注入：{reason}", file=sys.stderr); sys.exit(3)

    if args.model:
        model = args.model
    else:
        model = env_cfg.get(f"ANTHROPIC_DEFAULT_{args.tier.upper()}_MODEL")
    if not model:
        avail = ", ".join(k for k in ("haiku", "sonnet", "opus")
                          if env_cfg.get(f"ANTHROPIC_DEFAULT_{k.upper()}_MODEL")) or "无"
        print(f"provider「{label}」没有 {args.tier} 档的模型映射。可用档位: {avail}\n"
              f"提示: 用 --model 直接指定模型 ID，或在 cc-switch 里补齐档位映射。",
              file=sys.stderr); sys.exit(5)

    child = dict(os.environ)
    child["ANTHROPIC_BASE_URL"] = base
    key_field = _api_key_field(meta)
    # 双向清理冲突鉴权与云后端路由变量，避免宿主环境残留干扰第三方端点鉴权。
    for conflict_var in (
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
    ):
        child.pop(conflict_var, None)
    child[key_field] = token
    child["AI_CROSS_PEER"] = "1"  # 防套娃标记：被派方据此判定自己是子任务，不得再外派
    # token 只在 child 环境里，绝不打印
    # 注意：绝不能用 shell=True + 列表参数——Windows 下多行任务文本会在换行处被截断
    claude_bin = shutil.which("claude")
    if not claude_bin:
        print("找不到 claude CLI", file=sys.stderr); sys.exit(6)
    # 始终用 --output-format json：这是唯一能可靠拿到 is_error/api_error_status 的形式。
    # 否则 API 报错（400 模型不存在 / 529 过载）会 exit 0 并把错误文本伪装成正常回答塞进 stdout。
    # 下游拿到的仍是纯答案（我们只吐 data["result"]），输出契约不变。
    # 一问一答不续接，不留会话与自动记忆目录：否则每个临时目录都会在 ~/.claude/projects/ 里多一项
    cmd = [claude_bin, "-p", "--model", model, "--output-format", "json",
           "--no-session-persistence", "--settings", '{"autoMemoryEnabled":false}']
    # 只读护栏：--tools 作用在工具注册层（连 --permission-mode bypassPermissions 都压不过它），
    # 是 codex `-s read-only` 的等效物。--permission-mode 没有只读档，别用它。
    # 空串 = 禁用全部工具（纯文本任务最省）。
    cmd += ["--tools", args.tools]
    # task 走 stdin，不进 argv：--tools 是 variadic，位置参数会被它吞掉；
    # 且 Windows 下多行 prompt 经 argv 会在第一个换行处截断。
    try:
        res = subprocess.run(
            cmd, env=child, capture_output=True, text=True, input=task,
            encoding="utf-8", errors="replace", timeout=args.timeout,
        )
    except subprocess.TimeoutExpired:
        print(f"[超时] provider={args.provider} model={model} 超过 {args.timeout}s 未返回。\n"
              f"提示: 三种可能——①额度耗尽/欠费（端点挂住不返回、不报错）\n"
              f"      ②端点过载(529) ③模型 ID 无效(400 被 CLI 反复重试到超时)。\n"
              f"      别默认当成过载——先直接打端点看响应体，再决定是充值、熔断切备选还是纠正模型 ID。\n"
              f"      材料很大时还要先排查任务形态（见 channels.md「大材料怎么交给被派方」）。",
              file=sys.stderr)
        sys.exit(9)

    # 无论是否 --usage，都解析 json 并先检查 is_error（这一步是 400/529 伪装成答案的唯一拦截点）。
    try:
        data = json.loads(res.stdout)
    except (json.JSONDecodeError, TypeError):
        data = None
    if data is not None:
        if data.get("is_error") or data.get("api_error_status"):
            sys.stderr.write(
                f"[API 错误] provider={args.provider} model={model} "
                f"status={data.get('api_error_status')}\n{(data.get('result') or '')[:300]}\n"
            )
            sys.exit(8)
        sys.stdout.write(data.get("result", ""))
        if args.usage:
            u = data.get("usage", {}) or {}
            fresh = u.get("input_tokens", 0)
            cc = u.get("cache_creation_input_tokens", 0)
            cr = u.get("cache_read_input_tokens", 0)
            # input 总量 = 新增 + 缓存写 + 缓存读；其中 cache_read 计费远低于 fresh。
            # 注意：total_cost_usd 按 Anthropic 官方价计算，接第三方端点时无意义，故不输出。
            sys.stderr.write(
                f"\n[usage] provider={args.provider} model={model} "
                f"input={fresh + cc + cr} fresh={fresh} cache_create={cc} cache_read={cr} "
                f"output={u.get('output_tokens', 0)} "
                f"turns={data.get('num_turns', '?')} ms={data.get('duration_ms', '?')}\n"
            )
        sys.exit(0)

    # json 解析失败：多半是 CLI 自身失败（非模型层）。保持 stdout 干净，别把 blob 当答案吐出。
    sys.stderr.write(f"[调用失败] provider={args.provider} model={model} "
                     f"exit={res.returncode}\n{(res.stderr or res.stdout or '')[:300]}\n")
    sys.exit(res.returncode if res.returncode != 0 else 1)

def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    l = sub.add_parser("list")
    l.add_argument("--human", action="store_true", help="人类可读摘要（默认输出 JSON）")
    e = sub.add_parser("exec")
    e.add_argument("--provider", help="provider 名称（同 app_type 重名时请改用 --provider-id）")
    e.add_argument("--provider-id", dest="provider_id", help="稳定的 provider_id（优先于 --provider）")
    e.add_argument("--tier", default="haiku", choices=["haiku", "sonnet", "opus"])
    e.add_argument("--model")
    e.add_argument("--task")
    e.add_argument("--task-file", dest="task_file")
    e.add_argument("--tools", default="Read,Grep,Glob",
                   help='派发子进程可用的工具白名单（只读护栏）。默认 Read,Grep,Glob；'
                        '纯文本任务传 "" 禁用全部工具最省。')
    e.add_argument("--usage", action="store_true", help="在 stderr 打印 token 用量与耗时")
    e.add_argument("--timeout", type=int, default=180)
    a = p.parse_args()
    if a.cmd == "list":
        cmd_list(a)
    else:
        if not (a.provider or a.provider_id):
            p.error("exec 必须提供 --provider 或 --provider-id")
        cmd_exec(a)

if __name__ == "__main__":
    main()
