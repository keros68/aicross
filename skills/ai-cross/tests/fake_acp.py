# 测试用的假 ACP 服务：按命令行开关模拟各种情形。只用标准库。
import json
import os
import sys
import time

args = sys.argv[1:]
flag = lambda name: name in args  # noqa: E731
current = {"model": "vendor/model-a", "thinking": "high"}
sid = "s-1"


def send(message):
    print(json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False), flush=True)


def ask(message):
    send(message)
    return json.loads(sys.stdin.readline())


print("banner line that is not json", flush=True)
for line in sys.stdin:
    req = json.loads(line)
    method, rid = req.get("method"), req.get("id")
    if method == "initialize":
        send({"id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"close": {}}}}})
    elif method == "session/new":
        if flag("--auth-fail"):
            send({"id": rid, "error": {"code": -32000, "message": "Authentication required"}})
            continue
        result = {"sessionId": sid}
        if flag("--legacy-models"):
            result["models"] = {"currentModelId": current["model"],
                                "availableModels": [{"modelId": "vendor/model-a"}, {"modelId": "vendor/model-b"}]}
        else:
            result["configOptions"] = [
                {"id": "model", "category": "model", "currentValue": current["model"],
                 "options": [{"value": "vendor/model-a"}, {"value": "vendor/model-b"}]},
                {"id": "effort", "category": "thought_level", "currentValue": "high",
                 "options": [{"value": "low"}, {"value": "medium"}, {"value": "high"}, {"value": "max"}]},
            ]
        send({"id": rid, "result": result})
    elif method == "session/set_config_option":
        key = "model" if req["params"]["configId"] == "model" else "thinking"
        if key == "thinking" and flag("--reject-thinking"):
            send({"id": rid, "error": {"code": -32602, "message": "Invalid params: Unknown thinking value"}})
            continue
        before = current["model"]
        current[key] = req["params"]["value"]
        if flag("--bare-set"):
            send({"id": rid, "result": {}})
            continue
        shown = before if flag("--stale-model") else current["model"]  # --stale-model：报告里还是旧模型
        send({"id": rid, "result": {"configOptions": [
            {"id": "model", "category": "model", "currentValue": shown,
             "options": [{"value": "vendor/model-a"}, {"value": "vendor/model-b"}]},
            {"id": "effort", "category": "thought_level", "currentValue": current["thinking"],
             "options": [{"value": "low"}, {"value": "medium"}, {"value": "high"}, {"value": "max"}]}]}})
    elif method == "session/set_model":
        current["model"] = req["params"]["modelId"]
        send({"id": rid, "result": {}})
    elif method == "session/prompt":
        if flag("--hang"):
            time.sleep(120)
            continue
        if flag("--exit"):
            print("fatal: not logged in", file=sys.stderr, flush=True)
            sys.exit(1)
        notes = []
        if flag("--permission"):
            send({"method": "session/update",
                  "params": {"sessionId": sid, "update": {"sessionUpdate": "tool_call", "kind": "edit", "title": "Write a.txt"}}})
            reply = ask({"id": 900, "method": "session/request_permission",
                         "params": {"sessionId": sid, "toolCall": {"title": "Write a.txt"},
                                    "options": [{"optionId": "yes", "kind": "allow_always"},
                                                {"optionId": "no", "kind": "reject_once"}]}})
            notes.append("perm=" + json.dumps(reply.get("result", {}).get("outcome"), sort_keys=True))
        if flag("--fs"):
            reply = ask({"id": 901, "method": "fs/write_text_file",
                         "params": {"sessionId": sid, "path": "x.txt", "content": "x"}})
            notes.append("fs=" + str((reply.get("error") or {}).get("code")))
        if not flag("--empty"):
            text = f"answer model={current['model']} thinking={current['thinking']} peer={os.environ.get('AI_CROSS_PEER')}"
            send({"method": "session/update",
                  "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk",
                                                          "content": {"type": "text", "text": text + " " + " ".join(notes)}}}})
        send({"id": rid, "result": {"stopReason": "end_turn",
                                    "usage": {"inputTokens": 100, "outputTokens": 20, "cachedReadTokens": 30}}})
    elif method == "session/close":
        send({"id": rid, "result": {}})
