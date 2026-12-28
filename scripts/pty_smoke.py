#!/usr/bin/env python3
"""End-to-end smoke test: run the real `hefest` binary in a 100x30 pseudo-terminal, type
keystrokes, and check the results. Unix only (Windows ConPTY coverage arrives in M3).

Checks:
  * keys reach the app (splits, palette, layout save, new tab, help) and ctrl+q exits 0
  * M1: go-to-file opens a file from the workspace, it is highlighted, an edit is saved
    with its CRLF line endings intact, the file tree and project search work
  * the layout file is written and is valid JSON
  * the terminal is restored (alternate screen left)
  * idle CPU stays near zero (dirty-flag rendering)

Usage: python3 -I scripts/pty_smoke.py target/release/hefest
"""

import fcntl
import json
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

IDLE_SECONDS = 2.0
IDLE_CPU_BUDGET = 0.02  # fraction of one core

STEPS = [  # (wait before sending, bytes)
    # Started with a folder: the file tree opens on the left with focus.
    (0.8, b"\x1d\x1b[C"),  # ctrl+] right: focus the welcome pane on the right
    (0.3, b"\x1d|"),  # ctrl+] |: split right
    (0.3, b"\x1d-"),  # ctrl+] -: split down
    (0.3, b"hi"),  # routed to the focused scratch pane
    (0.3, b"\x10"),  # ctrl+p: palette
    (0.3, b"layout save"),
    (0.3, b"\r"),
    (0.8, b"\x1dn"),  # ctrl+] n: new tab
    (0.3, b"\x1bOP"),  # F1: help
    # M1: the help pane has focus, so the file opens in the tab's scratch pane.
    (0.3, b"\x0f"),  # ctrl+o: go to file
    (0.5, b"main"),
    (0.5, b"\r"),
    (0.8, b"// edited\r"),  # typed at the top of the file; enter keeps CRLF
    (0.3, b"\x13"),  # ctrl+s: save
    (0.5, b"\x05"),  # ctrl+e: file tree
    (0.3, b"\x1b[102;6u"),  # ctrl+shift+f (kitty encoding): Find in Files popup
    (0.3, b"println"),  # searches while typing
    (0.8, b"\x1b[13;5u"),  # ctrl+enter (kitty): keep the results in the Find window
    # Mouse (SGR encoding, 1-based): click ".gitignore", the third tree row (rows 1-3 are
    # the tall tabs, row 4 the tree's border, row 5 "src", which is open because "main.rs" in
    # it was opened by name). It opens in the editor; the tree keeps focus, so ctrl+] then
    # right moves to the editor.
    (0.5, b"\x1b[<0;5;7M\x1b[<0;5;7m"),
    (0.3, b"\x1d"),
    (0.3, b"\x1b[C"),
    (0.5, b"# m\r"),
    (0.3, b"\x13"),  # ctrl+s
]
MAIN_RS = b"fn main() {\r\n    println!(\"hi\");\r\n}\r\n"
SAVED_RS = b"// edited\r\n" + MAIN_RS
# The dark true-color theme's keyword color (fn): proves syntax highlighting reached the screen.
KEYWORD_SGR = b"38;2;198;120;221"

QUIT = b"\x11"  # ctrl+q


def wait_for_frame(fd: int, out: bytearray, pump) -> None:
    """Waits until hefest has drawn (so raw mode is on: before that the tty itself would
    eat keys like ctrl+u, its line-erase). A new binary's first launch can take a while."""
    deadline = time.time() + 10
    while time.time() < deadline and b"ctrl+q quit" not in out:
        pump(0.05)


def cpu_seconds(pid: int) -> float:
    out = subprocess.run(
        ["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True
    ).stdout.strip()
    # Formats: [[dd-]hh:]mm:ss[.ss]
    days = 0
    if "-" in out:
        d, out = out.split("-", 1)
        days = int(d)
    parts = [float(p) for p in out.split(":")]
    secs = 0.0
    for p in parts:
        secs = secs * 60 + p
    return days * 86400 + secs


def main() -> int:
    binary = os.path.abspath(sys.argv[1])
    root = tempfile.mkdtemp(prefix="hefest-smoke-")
    ws = os.path.join(root, "ws")
    os.makedirs(os.path.join(ws, "src"))
    os.makedirs(os.path.join(ws, "target"))
    with open(os.path.join(ws, "src", "main.rs"), "wb") as f:
        f.write(MAIN_RS)
    with open(os.path.join(ws, ".gitignore"), "wb") as f:
        f.write(b"target/\n")
    with open(os.path.join(ws, "target", "junk.rs"), "wb") as f:
        f.write(b"println ignored\n")
    # Not trusted: no language server starts, and no question about one takes the keys.
    os.makedirs(os.path.join(root, "data"))
    with open(os.path.join(root, "data", "trusted.json"), "w") as f:
        json.dump({os.path.realpath(ws): False}, f)
    env = dict(
        os.environ,
        HEFEST_KITTY_KEYBOARD="0",  # the harness cannot answer the keyboard query
        TERM="xterm-256color",
        COLORTERM="truecolor",
        HEFEST_CLIPBOARD="memory",
        HEFEST_CONFIG_DIR=os.path.join(root, "cfg"),
        HEFEST_DATA_DIR=os.path.join(root, "data"),
        HEFEST_STATE_DIR=os.path.join(root, "state"),
    )

    pid, fd = pty.fork()
    if pid == 0:
        os.execve(binary, [binary, ws], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    os.kill(pid, signal.SIGWINCH)

    out = bytearray()

    def pump(seconds: float) -> None:
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    return
                if not data:
                    return
                out.extend(data)

    failures = []
    wait_for_frame(fd, out, pump)
    for delay, data in STEPS:
        pump(delay)
        os.write(fd, data)
    pump(0.5)

    before = cpu_seconds(pid)
    pump(IDLE_SECONDS)
    idle = (cpu_seconds(pid) - before) / IDLE_SECONDS
    # `ps` reports CPU time with 10 ms resolution.
    if idle > IDLE_CPU_BUDGET:
        failures.append(f"idle CPU {idle:.1%} exceeds {IDLE_CPU_BUDGET:.0%}")

    os.write(fd, QUIT)
    status = None
    deadline = time.time() + 5
    while time.time() < deadline:
        pump(0.1)
        done, st = os.waitpid(pid, os.WNOHANG)
        if done:
            status = os.waitstatus_to_exitcode(st)
            break
    if status is None:
        os.kill(pid, signal.SIGKILL)
        failures.append("hefest did not exit after ctrl+q")
    elif status != 0:
        failures.append(f"hefest exited with status {status}")

    screen = bytes(out)
    for needle in [b"Scratch 3", b"Scratch 4", b"PALETTE", b"Layout saved",
                   b"Scratch 5", b"Keyboard shortcuts", b"Go to file", b"main.rs",
                   b"Saved main.rs", b"Files: ws", b"Find in Files", KEYWORD_SGR]:
        if needle not in screen:
            failures.append(f"never saw {needle.decode()!r} on screen")
    # ratatui redraws only changed cells, so text from later frames can be split by escape
    # sequences. Strip them to check the project search result row.
    plain = re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", screen)
    if b"src/main.rs:3" not in plain:
        failures.append("project search did not show the hit in src/main.rs line 3")
    if b"junk.rs" in plain:
        failures.append("a gitignored file showed up in the UI")
    if b"\x1b[?1049l" not in screen:
        failures.append("terminal was not restored (alternate screen not left)")

    with open(os.path.join(ws, "src", "main.rs"), "rb") as f:
        saved = f.read()
    if saved != SAVED_RS:
        failures.append(f"saved file differs: {saved!r}")
    with open(os.path.join(ws, ".gitignore"), "rb") as f:
        gitignore = f.read()
    if gitignore != b"# m\ntarget/\n":
        failures.append(f"mouse-opened .gitignore not edited as expected: {gitignore!r}")

    layout = os.path.join(root, "data", "layout.json")
    try:
        with open(layout) as f:
            snap = json.load(f)
        kinds = sorted(k for _, k in snap["tabs"][0]["panes"])
        if kinds != ["file_tree", "scratch", "scratch", "welcome"]:
            failures.append(f"saved layout has unexpected panes: {kinds}")
    except (OSError, ValueError, KeyError, IndexError) as e:
        failures.append(f"layout file missing or invalid: {e}")

    print(f"captured {len(screen)} bytes, idle CPU {idle:.2%}")
    failures.extend(git_main(binary))
    failures.extend(term_main(binary))
    failures.extend(agent_main(binary))
    failures.extend(session_main(binary))
    failures.extend(mcp_main(binary))
    if failures:
        for f in failures:
            print("FAIL:", f)
        return 1
    print("PASS")
    return 0



def term_main(binary: str) -> list:
    """A terminal pane: a command runs, a finished shell shows its footer, and quitting
    hefest ends the shell of another terminal."""
    failures = []
    root = tempfile.mkdtemp(prefix="hefest-term-smoke-")
    ws = os.path.join(root, "ws")
    os.makedirs(ws)
    env = dict(
        os.environ,
        HEFEST_KITTY_KEYBOARD="0",  # the harness cannot answer the keyboard query
        TERM="xterm-256color",
        SHELL="/bin/sh",
        HEFEST_CLIPBOARD="memory",
        HEFEST_CONFIG_DIR=os.path.join(root, "cfg"),
        HEFEST_DATA_DIR=os.path.join(root, "data"),
        HEFEST_STATE_DIR=os.path.join(root, "state"),
        HEFEST_AGENT_DATA="/of-another-hefest",  # as if an agent had started it
    )
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(binary, [binary, ws], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    os.kill(pid, signal.SIGWINCH)
    out = bytearray()

    def pump(seconds: float) -> None:
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    return
                if not data:
                    return
                out.extend(data)

    def plain() -> bytes:
        return re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", bytes(out))

    wait_for_frame(fd, out, pump)
    pump(0.3)
    os.write(fd, b"\x14")  # ctrl+t: new terminal
    pump(1.0)
    os.write(fd, b"echo hefest-$((6*7)); echo pid-$$-end; echo data-${HEFEST_AGENT_DATA:-none}-end\r")
    pump(1.0)
    found = re.search(rb"pid-(\d+)-end", plain())
    if b"hefest-42" not in plain():
        failures.append("term: command output never appeared")
    if b"data-none-end" not in plain():
        failures.append("term: a terminal was told what another Hefest told its agent")
    os.write(fd, b"exit 7\r")
    pump(1.0)
    if os.environ.get("HEFEST_SMOKE_DUMP"):
        with open(os.environ["HEFEST_SMOKE_DUMP"], "wb") as f:
            f.write(plain())
    if b"EXITED" not in plain() or b"(exited 7)" not in plain():
        failures.append("term: exit footer not shown")
    os.write(fd, b"\x1b")  # esc closes the finished terminal
    pump(0.5)
    os.write(fd, b"\x14")  # another terminal, left running
    pump(1.0)
    out.clear()
    os.write(fd, b"echo second-$$-end\r")
    pump(1.0)
    second = re.search(rb"second-(\d+)-end", plain())
    os.write(fd, QUIT)
    status = None
    deadline = time.time() + 5
    while time.time() < deadline:
        pump(0.1)
        done, st = os.waitpid(pid, os.WNOHANG)
        if done:
            status = os.waitstatus_to_exitcode(st)
            break
    if status is None:
        os.kill(pid, signal.SIGKILL)
        failures.append("term: hefest did not exit with a terminal open")
    if not found:
        failures.append("term: the shell did not report its pid")
    if second:
        shell = int(second.group(1))
        time.sleep(0.3)
        try:
            os.kill(shell, 0)
            failures.append(f"term: shell {shell} still running after quit")
            os.kill(shell, signal.SIGKILL)
        except ProcessLookupError:
            pass
    else:
        failures.append("term: the second terminal did not run")
    return failures


FAKE_CLAUDE = """#!/bin/sh
# A fake interactive Claude Code: runs the hook command from the --settings file Hefest
# passes (as Claude Code would), so status travels through the real `hefest hook`.
settings=""
while [ $# -gt 0 ]; do
  case "$1" in --settings) settings="$2"; shift ;; esac
  shift
done
hook=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["hooks"]["Stop"][0]["hooks"][0]["command"])' "$settings")
ev() { printf '%s' "$1" | sh -c "$hook"; }
ev '{"hook_event_name":"SessionStart","session_id":"smoke-1"}'
echo "fake-claude-ready"
while IFS= read -r line; do
  ev '{"hook_event_name":"UserPromptSubmit","prompt":"build it","session_id":"smoke-1"}'
  ev '{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"make smoke"}}'
  ev '{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}'
  echo "asked-for-permission"
done
"""


def agent_main(binary: str) -> list:
    """An agent pane running (fake) Claude Code: its hooks report through `hefest hook`,
    and a permission request shows as "needs you" in the pane title and the status bar."""
    failures = []
    root = tempfile.mkdtemp(prefix="hefest-agent-smoke-")
    ws = os.path.join(root, "ws")
    os.makedirs(ws)
    fake = os.path.join(root, "claude")
    with open(fake, "w") as f:
        f.write(FAKE_CLAUDE)
    os.chmod(fake, 0o755)
    cfg = os.path.join(root, "cfg")
    os.makedirs(cfg)
    with open(os.path.join(cfg, "config.yaml"), "w") as f:
        f.write(f'ui:\n  check_updates: false\nlsp:\n  enabled: false\nagents:\n  claude: "{fake}"\n  notify: false\n')
    env = dict(
        os.environ,
        HEFEST_KITTY_KEYBOARD="0",  # the harness cannot answer the keyboard query
        TERM="xterm-256color",
        HEFEST_CLIPBOARD="memory",
        HEFEST_CONFIG_DIR=cfg,
        HEFEST_DATA_DIR=os.path.join(root, "data"),
        HEFEST_STATE_DIR=os.path.join(root, "state"),
    )
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(binary, [binary, ws], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 140, 0, 0))
    os.kill(pid, signal.SIGWINCH)
    out = bytearray()

    def pump(seconds: float) -> None:
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    return
                if not data:
                    return
                out.extend(data)

    def plain() -> bytes:
        return re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", bytes(out))

    width = [140]

    def redrawn() -> bytes:
        """The whole screen, drawn again (a resize redraws every cell)."""
        width[0] = 139 if width[0] == 140 else 140
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, width[0], 0, 0))
        os.kill(pid, signal.SIGWINCH)
        start = len(out)
        pump(0.6)
        return re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", bytes(out[start:]))

    wait_for_frame(fd, out, pump)
    def until(text: str, screen) -> bool:
        """Whether it shows. New programs can take a while to start on a busy computer."""
        end = time.time() + 20
        while text.encode() not in screen():
            if time.time() > end:
                return False
            pump(0.2)
        return True

    os.write(fd, b"\x1da")  # ctrl+] a: new agent
    if not until("fake-claude-ready", plain):
        failures.append("agent: claude did not start in the pane")
    if not until("claude 1 · ready", redrawn):
        failures.append("agent: the SessionStart hook did not make it ready")
    os.write(fd, b"build it\r")
    if not until("asked-for-permission", plain):
        failures.append("agent: the prompt did not reach claude")
    if not until("needs you: permission for Bash", redrawn):
        failures.append("agent: the permission request was not shown as needing you")
    os.write(fd, QUIT)
    deadline = time.time() + 5
    while time.time() < deadline:
        pump(0.1)
        done, _ = os.waitpid(pid, os.WNOHANG)
        if done:
            break
    else:
        os.kill(pid, signal.SIGKILL)
        failures.append("agent: hefest did not exit")
    # It goes on without Hefest, until it is told to end.
    def ask(*words: str) -> str:
        done = subprocess.run([binary, "agents", *words], env=env, capture_output=True, text=True, timeout=20)
        return done.stdout + done.stderr

    if "needs you" not in ask():
        failures.append(f"agent: it does not go on in the background: {ask()}")
    ask("stop", "all")
    if "No agents" not in ask():
        failures.append(f"agent: it was not ended: {ask()}")
    agents = os.path.join(root, "state", "agents")
    if os.path.isdir(agents) and os.listdir(agents):
        failures.append(f"agent: the run's hook files were left behind: {os.listdir(agents)}")
    return failures


def session_main(binary: str) -> list:
    """A folder reopens as it was: a terminal opened in one run is back in the next."""
    failures = []
    root = tempfile.mkdtemp(prefix="hefest-session-smoke-")
    ws = os.path.join(root, "ws")
    os.makedirs(ws)
    env = dict(
        os.environ,
        HEFEST_KITTY_KEYBOARD="0",  # the harness cannot answer the keyboard query
        TERM="xterm-256color",
        SHELL="/bin/sh",
        HEFEST_CLIPBOARD="memory",
        HEFEST_CONFIG_DIR=os.path.join(root, "cfg"),
        HEFEST_DATA_DIR=os.path.join(root, "data"),
        HEFEST_STATE_DIR=os.path.join(root, "state"),
    )

    def run(keys: list) -> bytes:
        pid, fd = pty.fork()
        if pid == 0:
            os.execve(binary, [binary, ws], env)
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
        os.kill(pid, signal.SIGWINCH)
        out = bytearray()

        def pump(seconds: float) -> None:
            end = time.time() + seconds
            while time.time() < end:
                ready, _, _ = select.select([fd], [], [], 0.05)
                if ready:
                    try:
                        data = os.read(fd, 65536)
                    except OSError:
                        return
                    if not data:
                        return
                    out.extend(data)

        wait_for_frame(fd, out, pump)
        for k in keys:
            pump(0.5)
            os.write(fd, k)
        pump(1.0)
        os.write(fd, QUIT)
        deadline = time.time() + 5
        while time.time() < deadline:
            pump(0.1)
            done, _ = os.waitpid(pid, os.WNOHANG)
            if done:
                break
        else:
            os.kill(pid, signal.SIGKILL)
            failures.append("session: hefest did not exit")
        return re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", bytes(out))

    first = run([b"\x14", b"echo first-run\r"])  # ctrl+t: a terminal
    if b"first-run" not in first:
        failures.append("session: the terminal did not run in the first run")
    second = run([])
    if b"TERM" not in second:
        failures.append("session: the terminal was not restored in the second run")
    return failures


def mcp_main(binary: str) -> list:
    """`hefest mcp`: the brain answers MCP over stdio; a capture lands in the project brain."""
    import json
    import subprocess

    failures = []
    root = tempfile.mkdtemp(prefix="hefest-mcp-smoke-")
    ws = os.path.join(root, "ws")
    os.makedirs(os.path.join(ws, ".hefest", "brain", "gotcha"))
    with open(os.path.join(ws, ".hefest", "brain", "gotcha", "ci-cache.md"), "w") as f:
        f.write("---\nid: ci-cache\ntype: gotcha\n---\n# Clear the CI cache after a toolchain bump\n\nOr links fail.\n")
    env = dict(
        os.environ,
        HEFEST_KITTY_KEYBOARD="0",  # the harness cannot answer the keyboard query
        HEFEST_CONFIG_DIR=os.path.join(root, "cfg"),
        HEFEST_DATA_DIR=os.path.join(root, "data"),
        HEFEST_STATE_DIR=os.path.join(root, "state"),
    )
    msgs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "brain_search", "arguments": {"query": "CI cache toolchain"}}},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "brain_capture", "arguments": {"type": "fact", "title": "Smoke note", "body": "Made by the smoke test."}}},
    ]
    stdin = "".join(json.dumps(m) + "\n" for m in msgs)
    try:
        out = subprocess.run(
            [binary, "mcp", "--workspace", ws], input=stdin, capture_output=True, text=True, env=env, timeout=30
        )
    except subprocess.TimeoutExpired:
        return ["mcp: hefest mcp did not end when stdin closed"]
    replies = [json.loads(l) for l in out.stdout.splitlines() if l.strip()]
    if len(replies) != 3:
        return [f"mcp: expected 3 replies, got {len(replies)}: {out.stdout!r} {out.stderr!r}"]
    if replies[0].get("result", {}).get("serverInfo", {}).get("name") != "hefest-brain":
        failures.append(f"mcp: bad initialize reply {replies[0]}")
    found = replies[1]["result"]["content"][0]["text"]
    if not found.startswith("- ci-cache [gotcha]"):
        failures.append(f"mcp: search did not find the note: {found!r}")
    brain = os.path.join(ws, ".hefest", "brain")
    captured = sorted(f for d, _, fs in os.walk(brain) for f in fs)
    if captured != ["ci-cache.md", "smoke-note.md"]:
        failures.append(f"mcp: capture did not reach the project brain: {captured} {replies[2]}")
    return failures


def git_main(binary: str) -> list:
    """Source control in a real terminal: stage everything, commit, check the history."""
    root = tempfile.mkdtemp(prefix="hefest-smoke-git-")
    ws = os.path.join(root, "repo")
    os.makedirs(ws)

    def git(*args: str) -> str:
        return subprocess.run(["git", *args], cwd=ws, check=True, capture_output=True,
                              text=True, env=dict(os.environ, GIT_TERMINAL_PROMPT="0")).stdout

    git("init", "-q", "-b", "main")
    for k, v in [("user.name", "Smoke"), ("user.email", "smoke@example.com"),
                 ("commit.gpgsign", "false")]:
        git("config", k, v)
    with open(os.path.join(ws, "a.txt"), "w") as f:
        f.write("one\n")
    git("add", "a.txt")
    git("commit", "-q", "-m", "init")
    with open(os.path.join(ws, "a.txt"), "w") as f:
        f.write("one\ntwo\n")
    with open(os.path.join(ws, "b.txt"), "w") as f:
        f.write("new\n")

    env = dict(os.environ, TERM="xterm-256color", COLORTERM="truecolor",
               HEFEST_CLIPBOARD="memory",
               HEFEST_CONFIG_DIR=os.path.join(root, "cfg"),
               HEFEST_DATA_DIR=os.path.join(root, "data"),
               HEFEST_STATE_DIR=os.path.join(root, "state"))
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(binary, [binary, ws], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    os.kill(pid, signal.SIGWINCH)
    out = bytearray()

    def pump(seconds: float) -> None:
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    return
                if not data:
                    return
                out.extend(data)

    wait_for_frame(fd, out, pump)
    # ctrl+g source control, a stage all (asks for trust first: 2 and enter), a again, c message
    # box, type, ctrl+s commit.
    for delay, data in [(1.5, b"\x07"), (0.8, b"a"), (1.0, b"2"), (0.3, b"\r"), (1.5, b"a"),
                        (0.8, b"c"), (0.3, b"Smoke commit"),
                        (0.3, b"\x13")]:
        pump(delay)
        os.write(fd, data)
    pump(2.0)
    os.write(fd, QUIT)
    failures = []
    status = None
    deadline = time.time() + 5
    while time.time() < deadline:
        pump(0.1)
        done, st = os.waitpid(pid, os.WNOHANG)
        if done:
            status = os.waitstatus_to_exitcode(st)
            break
    if status is None:
        os.kill(pid, signal.SIGKILL)
        failures.append("git: hefest did not exit")
    elif status != 0:
        failures.append(f"git: hefest exited with status {status}")
    plain = re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", bytes(out))
    for needle in [b"Git (2)", b"main", b"Do you trust", b"Committed"]:
        if needle not in plain:
            failures.append(f"git: never saw {needle.decode()!r} on screen")
    log = git("log", "--format=%s")
    if log != "Smoke commit\ninit\n":
        failures.append(f"git: unexpected history {log!r}")
    if git("status", "--porcelain"):
        failures.append("git: work tree not clean after commit")
    return failures

if __name__ == "__main__":
    sys.exit(main())
