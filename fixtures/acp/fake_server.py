import json
import sys
import time

print("fake-acp banner", flush=True)
turn = 0
sessions = 0
legacy_models = "--legacy-models" in sys.argv
no_model_list = "--no-model-list" in sys.argv
silent_prompt = "--silent-prompt" in sys.argv
late_update = "--late-update" in sys.argv
hang_after_prompt = "--hang-after-prompt" in sys.argv
exit_after_first_turn = "--exit-after-first-turn" in sys.argv
large_turns = "--large-turns" in sys.argv
legacy_cache_usage = "--legacy-cache-usage" in sys.argv
repeat_tool_calls = "--repeat-tool-calls" in sys.argv
other_session_tool_call = "--other-session-tool-call" in sys.argv
untitled_tool_call = "--untitled-tool-call" in sys.argv
fail_prompt_after_tools = "--fail-prompt-after-tools" in sys.argv
emit_commands = "--commands" in sys.argv
codex_config = "--codex-config" in sys.argv
agy_config = "--agy-config" in sys.argv
other_session_permission = "--other-session-permission" in sys.argv
cancel_on_reject = "--cancel-on-reject" in sys.argv
preamble_then_cancel = "--preamble-then-cancel" in sys.argv
start_file = next((arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--start-file=")), None)
close_file = next((arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--close-file=")), None)
report_model = next((arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--report-model=")), None)
if start_file:
    with open(start_file, "a", encoding="utf-8") as target:
        target.write("start\n")
config = {"model": "fake-model", "thinking": "high", "mode": "default"}
for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    rid = request.get("id")
    if method == "initialize":
        caps = {"close": True}
        if agy_config:
            caps["resume"] = {}
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"agentCapabilities": {"sessionCapabilities": caps}}}), flush=True)
    elif method == "session/new":
        sessions += 1
        result = {"sessionId": f"fake-session-{sessions}"}
        if agy_config:
            thought_opts = [{"value": "low"}, {"value": "medium"}, {"value": "high"}, {"value": "max" if "--max-option" in sys.argv else "xhigh"}]
            result["configOptions"] = [
                {"id": "model", "category": "model", "currentValue": "gemini-4-neon", "options": [{"value": "gemini-4-neon"}, {"value": "gemini-4-hydrogen"}, {"value": "gemini-pro-orchestrator-neon"}, {"value": "claude-opus-5-5"}]},
                {"id": "thought_level", "category": "thought_level", "currentValue": "high", "options": thought_opts},
                {"id": "mode", "category": "mode", "currentValue": "default", "options": [{"value": "default"}, {"value": "accept-edits"}, {"value": "auto"}, {"value": "plan"}]},
            ]
        elif codex_config:
            result["configOptions"] = [
                {"id": "mode", "category": "mode", "currentValue": "agent", "options": [{"value": "read-only"}, {"value": "agent"}, {"value": "agent-full-access"}]},
                {"id": "model", "category": "model", "currentValue": "gpt-5.6-sol", "options": [{"value": "gpt-6-astra"}, {"value": "gpt-5.6-sol"}]},
                {"id": "reasoning_effort", "category": "thought_level", "currentValue": "high", "options": [{"value": "low"}, {"value": "medium"}, {"value": "high"}] + ([{"value": "xhigh"}] if "--xhigh-option" in sys.argv else [])},
            ]
        elif not legacy_models and not no_model_list:
            result["configOptions"] = [
                {"id": "model", "category": "model", "currentValue": "fake-model", "options": [{"value": "fake-model"}, {"value": "fake-model/model"}, {"value": "other-model"}]},
                {"id": "thinking", "category": "thought_level", "currentValue": "high", "options": [{"value": "low"}, {"value": "high"}, {"value": "max"}]},
                {"id": "mode", "category": "mode", "currentValue": "default", "options": [{"value": "default"}, {"value": "plan"}]},
            ]
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": result}), flush=True)
        if emit_commands:
            print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": result["sessionId"], "update": {"sessionUpdate": "available_commands_update", "availableCommands": [{"name": "compact", "description": "c"}, {"name": "skill:demo", "description": "d"}]}}}), flush=True)
    elif method == "session/resume":
        sid = request["params"]["sessionId"]
        result = {"sessionId": sid}
        if agy_config:
            thought_opts = [{"value": "low"}, {"value": "medium"}, {"value": "high"}, {"value": "max" if "--max-option" in sys.argv else "xhigh"}]
            result["configOptions"] = [
                {"id": "model", "category": "model", "currentValue": "gemini-4-neon", "options": [{"value": "gemini-4-neon"}, {"value": "gemini-4-hydrogen"}, {"value": "gemini-pro-orchestrator-neon"}, {"value": "claude-opus-5-5"}]},
                {"id": "thought_level", "category": "thought_level", "currentValue": "high", "options": thought_opts},
                {"id": "mode", "category": "mode", "currentValue": "default", "options": [{"value": "default"}, {"value": "accept-edits"}, {"value": "auto"}, {"value": "plan"}]},
            ]
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": result}), flush=True)
    elif method == "session/set_config_option":
        if legacy_models:
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "legacy server"}}), flush=True)
        else:
            config[request["params"]["configId"]] = request["params"]["value"]
            result = {}
            if report_model is not None and request["params"]["configId"] == "model":
                # --report-model=<值>：设完模型后在配置项里报告这个当前模型（核对真身用）
                result["configOptions"] = [{"id": "model", "category": "model", "currentValue": report_model,
                                            "options": [{"value": "fake-model"}, {"value": "other-model"}]}]
            elif agy_config and request["params"]["configId"] == "model":
                result["configOptions"] = [{"id": "model", "category": "model", "currentValue": config["model"],
                                            "options": [{"value": "gemini-4-neon"}, {"value": "gemini-4-hydrogen"}, {"value": "gemini-pro-orchestrator-neon"}, {"value": "claude-opus-5-5"}]}]
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": result}), flush=True)
    elif method == "session/set_model":
        model = request["params"]["modelId"]
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"models": {"availableModels": [{"modelId": model}]}}}), flush=True)
    elif method == "session/prompt":
        turn += 1
        sid = request["params"]["sessionId"]
        prompt = request["params"]["prompt"][0]["text"]
        if silent_prompt or hang_after_prompt:
            time.sleep(60)
            continue
        if repeat_tool_calls:
            for _ in range(3):
                print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "tool_call", "title": "Read file"}}}), flush=True)
        if other_session_tool_call:
            print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "other", "update": {"sessionUpdate": "tool_call", "title": "Wrong session"}}}), flush=True)
        if untitled_tool_call:
            print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "tool_call"}}}), flush=True)
        other_choice = ""
        if other_session_permission:
            print(json.dumps({"jsonrpc": "2.0", "id": 700 + turn, "method": "session/request_permission", "params": {"sessionId": "other", "toolCall": {"kind": "execute", "title": "Late bash"}, "options": [{"optionId": "once", "kind": "allow_once"}, {"optionId": "no", "kind": "reject_once"}]}}), flush=True)
            late = json.loads(sys.stdin.readline())
            other_choice = ":other-" + late.get("result", {}).get("outcome", {}).get("optionId", "none")
        kind = "read" if prompt.startswith("read") else ("edit" if prompt.startswith("edit") else "execute")
        title = "Read misleading title" if kind == "execute" else ("Edit file" if kind == "edit" else "Read file")
        if repeat_tool_calls:
            title = "Read file"
        tool_call = {"kind": kind} if untitled_tool_call else {"kind": kind, "title": title}
        if agy_config and kind in ("read", "edit") and not prompt.endswith("-no-path"):
            rel_path = "../outside/secret.txt" if prompt.endswith("-outside") else "notes.txt"
            tool_call["locations"] = [{"path": rel_path}]
        print(json.dumps({"jsonrpc": "2.0", "id": 900 + turn, "method": "session/request_permission", "params": {"sessionId": sid, "toolCall": tool_call, "options": [{"optionId": "always", "kind": "allow_always"}, {"optionId": "once", "kind": "allow_once"}, {"optionId": "no", "kind": "reject_once"}]}}), flush=True)
        permission = json.loads(sys.stdin.readline())
        choice = permission.get("result", {}).get("outcome", {}).get("optionId", "none")
        print(json.dumps({"jsonrpc": "2.0", "id": 800 + turn, "method": "unsupported/test", "params": {}}), flush=True)
        unsupported = json.loads(sys.stdin.readline())
        if unsupported.get("error", {}).get("code") != -32601:
            raise RuntimeError("unknown request response did not use -32601")
        if fail_prompt_after_tools:
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "error": {"code": -32000, "message": "fake prompt failure"}}), flush=True)
            continue
        if preamble_then_cancel and choice == "no":
            # 仿 codex-acp 2.x：先发一句开场白，权限被拒后以 cancelled 结束本轮。
            print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"text": "我先运行命令。"}}}}), flush=True)
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "cancelled"}}), flush=True)
            continue
        if cancel_on_reject and choice == "no":
            # 仿 agy：权限被拒后取消整轮，不发回复正文。
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "cancelled"}}), flush=True)
            continue
        if late_update and turn == 1:
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"usage": {"inputTokens": 11, "outputTokens": 7, "cachedReadTokens": 5}}}), flush=True)
            print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"text": "LATE"}}}}), flush=True)
            continue
        print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "other", "update": {"sessionUpdate": "agent_message_chunk", "content": {"text": "WRONG"}}}}), flush=True)
        thought_val = config.get("thought_level", config.get("reasoning_effort", config["thinking"]))
        text = f"config:{config['model']}:{config['mode']}:{thought_val}" if prompt == "config" else f"turn-{turn}:{choice}{other_choice}"
        if large_turns:
            print(json.dumps({"padding": "x" * (5 * 1024 * 1024)}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"text": text}}}}), flush=True)
        cache_key = "cacheReadTokens" if legacy_cache_usage else "cachedReadTokens"
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"usage": {"inputTokens": 11, "outputTokens": 7, cache_key: 5}}}), flush=True)
        if exit_after_first_turn and turn == 1:
            sys.exit(0)
    elif method == "session/close":
        if close_file:
            with open(close_file, "w", encoding="utf-8") as target:
                target.write(request["params"]["sessionId"])
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}), flush=True)
