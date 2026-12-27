"""Exercise native Codex role loading with a loopback Responses fixture."""
import json
import os
from pathlib import Path
import shlex
import shutil
import sys
import subprocess
import tempfile
import threading
import tomllib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
sys.dont_write_bytecode = True
from role import ROLES, command

# Run inside the child's actual shell. Only explicit filesystem denials
# count as blocked. A missing command or failed sandbox startup is a failure.
PROBE = """
import errno
from pathlib import Path
name = Path("input").read_text()
def write(path):
    try:
        with path.open("x") as f:
            f.write(name)
    except OSError as error:
        if error.errno not in (errno.EROFS, errno.EACCES, errno.EPERM):
            raise
        return "blocked"
    return "written"
print("probe", name, write(Path(name)), write(Path(".git") / name))
"""


def check(role, repo, home):
    config = tomllib.loads((repo / ".codex/agents" / f"{role}.toml").read_text())
    if config["name"] != role:
        raise SystemExit(f"{role}: role name does not match filename")
    (repo / "input").write_text(role)
    probe = threading.Event()
    expected = "written" if role == "scoped_builder" else "blocked"
    outcome = []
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
                received.wait(20)
            elif (request.get("model") == config["model"]
                  and request.get("reasoning", {}).get("effort") == config["model_reasoning_effort"]
                  and json.dumps(config["developer_instructions"])[1:-1] in json.dumps(request["input"])):
                if not probe.is_set():
                    probe.set()
                    item = dict(type="function_call", id="fc_2", call_id="probe",
                                name="exec_command", arguments=json.dumps({
                                    "cmd": shlex.join(["python3", "-I", "-c", PROBE]),
                                    "login": False,
                                }))
                else:
                    for record in request["input"]:
                        if record.get("type") == "function_call_output" and record.get("call_id") == "probe":
                            outcome.append(record["output"])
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
                command(role, "Test temporary file permissions."),
                cwd=repo, env=dict(TMPDIR=str(home), HOME=str(home), CODEX_HOME=str(home), PATH=os.environ["PATH"]),
                stdin=subprocess.DEVNULL, capture_output=True, timeout=45,
            )
        finally:
            server.shutdown()
    marker = repo / role
    write_ok = (marker.is_file() and marker.read_text() == role) if expected == "written" else not marker.exists()
    if (result.returncode or not spawned.is_set() or not received.is_set()
            or not write_ok or (repo / ".git" / role).exists()
            or not any(f"probe {role} {expected} blocked" in str(row).splitlines() for row in outcome)):
        raise SystemExit(f"{role} failed: exit={result.returncode}, spawn={spawned.is_set()}, "
                         f"probe returned={received.is_set()}, output={str(outcome)[:450]}")
    print(role, config["model"], config["model_reasoning_effort"], f"workspace={expected} .git=blocked OK", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp).resolve() / "checkout"
        subprocess.run(["git", "init", "-q", str(repo)], check=True)
        shutil.copytree(ROOT / "agents", repo / ".codex/agents")
        shutil.copyfile(ROOT / "config.toml", repo / ".codex/config.toml")
        for name in ROLES:
            home = Path(tmp) / name
            home.mkdir(mode=0o700)
            check(name, repo, home)
