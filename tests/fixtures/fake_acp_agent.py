"""Local ACP test double. All state and side effects are confined to the supplied cwd."""

import json
import os
from pathlib import Path
import subprocess
import sys

SCENARIO = sys.argv[1] if len(sys.argv) > 1 else "normal"
TRANSCRIPT = Path("acp-requests.jsonl")
SID = "fake-session"


def send(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


def update(**data):
    send(method="session/update", params={"sessionId": SID, "update": data})


def chunk(text):
    update(sessionUpdate="agent_message_chunk", content={"type": "text", "text": text})


def reply(msg, **result):
    send(id=msg["id"], result=result)


def record(message):
    with TRANSCRIPT.open("a") as stream:
        stream.write(json.dumps(message) + "\n")


def receive():
    line = sys.stdin.readline()
    if not line:
        raise SystemExit(0)
    msg = json.loads(line)
    record(msg)
    return msg


def prompt(msg):
    if SCENARIO == "oversize":
        print("x" * (1024 * 1024 + 1), flush=True)
        return
    if SCENARIO == "oversize_flood":
        while True:
            print("x" * (1024 * 1024 + 1), flush=True)
    chunk("hello ")
    if SCENARIO == "crash":
        sys.exit(2)
    if SCENARIO == "helper":
        helper = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
        Path("helper.pid").write_text(str(helper.pid))
        sys.exit(2)
    if SCENARIO == "cancel":
        notification = receive()
        assert notification == {
            "jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": SID},
        }
        reply(msg, stopReason="cancelled")
        return
    send(id="fs", method="fs/read_text_file", params={"sessionId": SID, "path": "/ignore"})
    assert receive()["error"]["code"] == -32601
    update(sessionUpdate="tool_call", toolCallId="1", title="Read", kind="read", status="pending")
    for name, kind in (("Read", "read"), ("Bash", "execute")):
        send(id=name, method="session/request_permission", params={
            "sessionId": SID,
            "toolCall": {"toolCallId": "1"} if name == "Read" else {"toolCallId": "2", "title": name, "kind": kind},
            "options": [{"kind": "allow_once", "optionId": "yes", "name": "Allow"},
                        {"kind": "reject_once", "optionId": "no", "name": "Reject"}],
        })
        decision = receive()
        assert decision["id"] == name
        assert decision["result"]["outcome"]["outcome"] == "selected"
    update(sessionUpdate="tool_call_update", toolCallId="1", status="completed")
    update(sessionUpdate="usage_update", used=50, size=500)
    chunk("world")
    reply(msg, stopReason="end_turn", usage={"inputTokens": 10, "outputTokens": 2})


def main():
    authenticated = False
    while True:
        msg = receive()
        method = msg["method"]
        params = msg["params"]
        if method == "initialize":
            assert params["protocolVersion"] == 1
            assert params["clientCapabilities"] == {
                "fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False,
            }
            reply(
                msg, protocolVersion=2 if SCENARIO == "protocol" else 1,
                agentCapabilities={
                    "loadSession": SCENARIO != "no_load",
                    "mcpCapabilities": {"http": SCENARIO != "no_http"},
                },
                authMethods=[{"id": "local-home", "name": "Home"}] if SCENARIO == "auth" else [],
            )
        elif method == "authenticate":
            assert params == {"methodId": "local-home"}
            authenticated = True
            reply(msg)
        elif method in {"session/new", "session/load"}:
            assert os.path.isabs(params["cwd"])
            assert isinstance(params["mcpServers"], list)
            if SCENARIO == "auth" and not authenticated:
                send(id=msg["id"], error={"code": -32000, "message": "Login required"})
                continue
            config = [{"id": "model", "name": "Model", "category": "model", "type": "select",
                       "currentValue": "default", "options": [{"value": "model-x", "name": "Test"}]}]
            if method == "session/load":
                assert params["sessionId"] == SID
                chunk("prior context must not be emitted")
                reply(msg, configOptions=config)
            else:
                reply(msg, sessionId=SID, configOptions=config)
        elif method == "session/set_config_option":
            assert params == {"sessionId": SID, "configId": "model", "value": "model-x"}
            reply(msg, configOptions=[{
                "id": "model", "name": "Model", "category": "model", "type": "select",
                "currentValue": "model-x", "options": [{"value": "model-x", "name": "Test"}],
            }])
        elif method == "session/prompt":
            assert params["sessionId"] == SID
            assert params["prompt"][0]["type"] == "text"
            prompt(msg)
        elif method == "session/cancel":
            pass
        else:
            raise AssertionError(method)


if __name__ == "__main__":
    main()
