"""Exercise native Codex role loading with a loopback Responses fixture."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import tomllib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]
ROLES = ("scout", "explorer", "scoped_builder", "evidence_reviewer")


def check(role, repo, home):
    config = tomllib.loads((repo / ".codex/agents" / f"{role}.toml").read_text())
    if config["name"] != role:
        raise SystemExit(f"{role}: role name does not match filename")
    received = threading.Event()
    spawned = threading.Event()
    requested = threading.Event()

    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            # The parent receives a single scripted tool call. Let Codex select
            # the child model and instructions through the real role loader.
            spawn = next((
                (group.get("name") if "tools" in group else None, tool)
                for group in request.get("tools", [])
                for tool in group.get("tools", [group])
                if tool.get("name") == "spawn_agent"
            ), None)
            item = dict(type="message", id="msg_1", role="assistant",
                        content=[dict(type="output_text", text="done")])
            if spawn and not requested.is_set():
                requested.set()
                namespace, tool = spawn
                args = dict(agent_type=role, message="Return done.")
                if "task_name" in tool["parameters"]["properties"]:
                    args.update(task_name=role, fork_turns="none")
                else:
                    args.update(fork_context=False)
                item = dict(type="function_call", id="fc_1", call_id="role_test",
                            name="spawn_agent", arguments=json.dumps(args))
                if namespace:
                    item["namespace"] = namespace
            elif spawn:
                for result in request["input"]:
                    if (result.get("call_id") == "role_test"
                            and result.get("type") == "function_call_output"):
                        try:
                            output = json.loads(result["output"])
                        except (TypeError, ValueError):
                            continue
                        if output.get("agent_id") or output.get("task_name") == f"/root/{role}":
                            spawned.set()
                # Keep the parent alive until the child has made its request.
                received.wait(10)
            elif (request.get("model") == config["model"]
                  and request.get("reasoning", {}).get("effort") == config["model_reasoning_effort"]
                  and json.dumps(config["developer_instructions"])[1:-1] in json.dumps(request["input"])):
                received.set()

            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for event in [
                dict(type="response.created", response=dict(id="resp_1")),
                dict(type="response.output_item.done", item=item),
                dict(type="response.completed", response=dict(id="resp_1", status="completed", output=[item])),
            ]:
                self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        (home / "config.toml").write_text(f"""model_provider = "fixture"
[model_providers.fixture]
name = "fixture"
base_url = "http://127.0.0.1:{server.server_port}/v1"
wire_api = "responses"
[projects.{json.dumps(str(repo))}]
trust_level = "trusted"
""")
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            result = subprocess.run(
                ["codex", "exec", "--ephemeral", "--json", "Test one role."],
                cwd=repo, env=dict(HOME=str(home), CODEX_HOME=str(home), PATH=os.environ["PATH"]),
                stdin=subprocess.DEVNULL, capture_output=True, timeout=45,
            )
        finally:
            server.shutdown()
    if result.returncode or not spawned.is_set() or not received.is_set():
        raise SystemExit(f"{role} failed: exit={result.returncode}, spawn={spawned.is_set()}, "
                         f"child model, effort and instructions matched={received.is_set()}")
    print(role, config["model"], config["model_reasoning_effort"], "OK", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp).resolve() / "checkout"
        subprocess.run(["git", "init", "-q", str(repo)], check=True)
        shutil.copytree(ROOT / "agents", repo / ".codex/agents")
        shutil.copyfile(ROOT / "config.toml", repo / ".codex/config.toml")
        for name in ROLES:
            home = Path(tmp) / name
            home.mkdir()
            check(name, repo, home)
