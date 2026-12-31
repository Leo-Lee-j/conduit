"""Inspect a synthetic Codex turn against a loopback model endpoint."""

import argparse
import http.server
import json
import os
from pathlib import Path
import queue
import subprocess
import tempfile
import threading


SELECTED = "BRAINSTORM_SELECTED_7242"
PROJECT = "BRAINSTORM_PROJECT_4145"
HOME = "BRAINSTORM_HOME_4673"
FLAGS = ("apps", "browser_use", "code_mode", "computer_use", "goals", "hooks",
         "multi_agent", "multi_agent_v2", "plugins", "shell_tool", "unified_exec",
         "view_image")


class Stub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        size = int(self.headers.get("Content-Length", "0"))
        if size > 2_000_000:
            self.send_error(413)
            return
        body = self.rfile.read(size)
        if self.path.endswith("/responses"):
            self.server.requests.put(json.loads(body))
        self.send_error(400, "Probe stopped at outbound request")


def rpc(process, cwd, disabled, isolated):
    incoming = queue.Queue()

    def read():
        for line in process.stdout:
            incoming.put(json.loads(line))
        incoming.put(None)

    threading.Thread(target=read, daemon=True).start()

    def call(method, params=None, request_id=None):
        message = {"method": method}
        if params is not None:
            message["params"] = params
        if request_id is not None:
            message["id"] = request_id
        print(json.dumps(message), file=process.stdin, flush=True)
        if request_id is None:
            return None
        while True:
            message = incoming.get(timeout=15)
            if message is None:
                raise RuntimeError(f"Codex exited during {method}")
            if message.get("id") == request_id:
                if "error" in message:
                    raise RuntimeError(f"{method}: {message['error']}")
                return message["result"]

    call("initialize", {"clientInfo": {"name": "brainstorm_probe", "version": "0.1"},
                        "capabilities": {"experimentalApi": True}}, 1)
    call("initialized")
    params = {"cwd": str(cwd), "ephemeral": True, "approvalPolicy": "never", "sandbox": "read-only"}
    if disabled:
        params["config"] = {f"features.{flag}": False for flag in FLAGS}
    if isolated:
        params["environments"] = []
    started = call("thread/start", params, 2)
    call("turn/start", {"threadId": started["thread"]["id"],
                        "input": [{"type": "text", "text": SELECTED}]}, 3)


def probe(executable, disabled, isolated):
    with tempfile.TemporaryDirectory(prefix="conduit-brainstorm-") as root:
        home = Path(root, "codex")
        cwd = Path(root, "workspace")
        home.mkdir()
        cwd.mkdir()
        (home / "AGENTS.md").write_text(HOME, encoding="utf-8")
        (cwd / "AGENTS.md").write_text(PROJECT, encoding="utf-8")
        inherited = ("SystemRoot", "WINDIR", "PATH", "PATHEXT", "TEMP", "TMP")
        env = {key: os.environ[key] for key in inherited if key in os.environ}
        env.update(CODEX_HOME=str(home), BRAINSTORM_PROBE_KEY="synthetic-key",
                   HOME=root, USERPROFILE=root, LOCALAPPDATA=root, APPDATA=root,
                   NO_PROXY="127.0.0.1,localhost")
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub) as server:
            server.requests = queue.Queue()
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            config = f'''
model = "gpt-5.4"
model_provider = "probe"
web_search = "disabled"
[model_providers.probe]
name = "Local probe"
base_url = "http://127.0.0.1:{server.server_port}/v1"
wire_api = "responses"
env_key = "BRAINSTORM_PROBE_KEY"
[features]
multi_agent = true
multi_agent_v2 = false
'''
            (home / "config.toml").write_text(config, encoding="utf-8")
            stderr = Path(root, "stderr.txt")
            try:
                with stderr.open("w", encoding="utf-8") as errors, subprocess.Popen(
                    [executable, "app-server", "--listen", "stdio://"], cwd=cwd, env=env,
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors,
                    text=True, encoding="utf-8",
                ) as process:
                    try:
                        rpc(process, cwd, disabled, isolated)
                        payload = server.requests.get(timeout=20)
                    finally:
                        process.kill()
            finally:
                server.shutdown()
                thread.join()
        serialized = json.dumps(payload)
        return {
            "tools": [{key: tool[key] for key in ("type", "name") if key in tool}
                      for tool in payload.get("tools", [])],
            "selected_material_present": SELECTED in serialized,
            "project_instructions_present": PROJECT in serialized,
            "home_instructions_present": HOME in serialized,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    executable = str(args.executable.resolve(strict=True))
    report = {"version": subprocess.check_output([executable, "--version"], text=True).strip()}
    for name, disabled, isolated in [("baseline", False, False),
                                     ("flags_disabled", True, False),
                                     ("flags_and_environment_disabled", True, True)]:
        try:
            report[name] = probe(executable, disabled, isolated)
        except (OSError, RuntimeError, queue.Empty) as error:
            report[name] = {"error": str(error) or type(error).__name__}
    result = json.dumps(report, indent=2) + "\n"
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(result, encoding="utf-8")
    print(result, end="")
    return int(any("error" in value for value in report.values() if isinstance(value, dict)))


if __name__ == "__main__":
    raise SystemExit(main())
