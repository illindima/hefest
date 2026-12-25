#!/usr/bin/env python3
"""Presses every default key binding in the real `hefest` binary and checks it ran.

Every binding in DEFAULT_BINDINGS (crates/hefest-core/src/keymap.rs) is sent as the bytes a
terminal really sends, in both keyboard encodings:

  * legacy: what every terminal sends (ctrl+] is byte 0x1d, arrows are ESC [ C, ...);
  * kitty:  the kitty keyboard protocol (CSI u), as kitty, Ghostty, WezTerm and iTerm2 send.

Each press runs in a fresh Hefest (so one command cannot hide the next), from two places:

  * a normal pane (the welcome pane): every key must run its command;
  * a terminal pane: the leader and the keys Hefest keeps (ctrl+q, ctrl+shift+..., F6,
    ctrl+pageup/pagedown) must run; the rest belong to the program in the pane (a shell,
    Claude Code), and the table says so.

Hefest logs each command a key runs (HEFEST_LOG=hefest_keys=debug); this reads that log.
`ctrl+shift+<letter>` cannot be told from `ctrl+<letter>` in the legacy encoding: those
are only checked with kitty, and the unit test
`every_default_binding_works_and_each_command_has_a_key_any_terminal_sends` makes sure each
such command also has a leader key.

Fake `claude` and `copilot` programs are put first on PATH; HOME and every Hefest folder
point into a temporary directory.

Usage: python3 -I scripts/keys_check.py target/release/hefest [filter]
"""

import concurrent.futures
import fcntl
import glob
import os
import pty
import re
import select
import shutil
import signal
import struct
import sys
import tempfile
import termios
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
KEYMAP = os.path.join(ROOT, "crates", "hefest-core", "src", "app", "keymap.rs")

# Keys Hefest keeps while a terminal pane has focus (see `reserved_in_terminals`).
def reserved_in_terminal(first: dict) -> bool:
    m, code = first["mods"], first["code"]
    if "cmd" in m:
        return True
    if code in ("]", "q") and "ctrl" in m and "alt" not in m:
        return True
    if len(code) == 1 and code.isalpha() and "ctrl" in m and "shift" in m:
        return True
    if code in ("pageup", "pagedown") and "ctrl" in m:
        return True
    return code == "f6"


def bindings() -> list:
    text = open(KEYMAP, encoding="utf-8").read()
    block = text.split("pub const DEFAULT_BINDINGS", 1)[1].split("];", 1)[0]
    return re.findall(r'\(\s*"([^"]+)",\s*"([^"]+)"\s*\)', block)


def parse_key(s: str) -> dict:
    if s == "+":
        mods, code = set(), "+"
    else:
        *mods, code = s.split("+")
        mods = set(mods)
    if len(code) == 1 and code.isalpha() and code.isupper():
        mods.add("shift")
        code = code.lower()
    if code == "backtab":
        mods.add("shift")
        code = "tab"
    return {"mods": mods, "code": code}


def mod_param(mods: set) -> int:
    return 1 + ("shift" in mods) + 2 * ("alt" in mods) + 4 * ("ctrl" in mods) + 8 * ("cmd" in mods)


SPECIAL = {  # name: (legacy no-mods bytes, CSI number, CSI final) for ESC [ n ; m final
    "up": (b"\x1b[A", 1, "A"),
    "down": (b"\x1b[B", 1, "B"),
    "right": (b"\x1b[C", 1, "C"),
    "left": (b"\x1b[D", 1, "D"),
    "f1": (b"\x1bOP", 1, "P"),
    "f2": (b"\x1bOQ", 1, "Q"),
    "f3": (b"\x1bOR", 1, "R"),
    "f4": (b"\x1bOS", 1, "S"),
    "f5": (b"\x1b[15~", 15, "~"),
    "f6": (b"\x1b[17~", 17, "~"),
    "f7": (b"\x1b[18~", 18, "~"),
    "f8": (b"\x1b[19~", 19, "~"),
    "f9": (b"\x1b[20~", 20, "~"),
    "f10": (b"\x1b[21~", 21, "~"),
    "f11": (b"\x1b[23~", 23, "~"),
    "f12": (b"\x1b[24~", 24, "~"),
    "pageup": (b"\x1b[5~", 5, "~"),
    "pagedown": (b"\x1b[6~", 6, "~"),
}


def encode(key: dict, kitty: bool):
    """The bytes for one key, or None if this encoding cannot express it."""
    m, code = key["mods"], key["code"]
    if code in SPECIAL:
        plain, n, final = SPECIAL[code]
        if not m:
            return plain
        return f"\x1b[{n};{mod_param(m)}{final}".encode()
    if code == "tab":
        if "shift" in m and m <= {"shift"}:
            return b"\x1b[9;2u" if kitty else b"\x1b[Z"
        if not m:
            return b"\t"
    if code == "enter" and not m:
        return b"\r"
    if code == "esc" and not m:
        return b"\x1b[27u" if kitty else b"\x1b"
    if len(code) != 1:
        return None
    ch = code
    if kitty:
        if not (m - {"shift"}):
            return (ch.upper() if "shift" in m else ch).encode()
        return f"\x1b[{ord(ch)};{mod_param(m)}u".encode()
    # Legacy.
    if "cmd" in m:
        return None
    out = ch.upper() if "shift" in m else ch
    if "ctrl" in m:
        if "shift" in m and ch.isalpha():
            return None  # the same bytes as ctrl+<letter>
        c = ch.upper()
        if ch == "/":
            return b"\x1f"
        if "@" <= c <= "_":
            out = chr(ord(c) & 0x1F)
        else:
            return None
    b = out.encode()
    return b"\x1b" + b if "alt" in m else b


class Hefest:
    def __init__(self, binary: str, kitty: bool, fakebin: str):
        self.root = tempfile.mkdtemp(prefix="hefest-keys-")
        ws = os.path.join(self.root, "ws")
        os.makedirs(os.path.join(ws, "src"))
        os.makedirs(os.path.join(self.root, "cfg"), exist_ok=True)
        with open(os.path.join(self.root, "cfg", "config.yaml"), "w") as f:
            f.write("ui:\n  check_updates: false\nlsp:\n  enabled: false\n")
        with open(os.path.join(ws, "src", "main.rs"), "w") as f:
            f.write("fn main() {}\n")
        env = dict(
            os.environ,
            HOME=self.root,
            PATH=fakebin + os.pathsep + os.environ.get("PATH", ""),
            TERM="xterm-256color",
            HEFEST_KITTY_KEYBOARD="1" if kitty else "0",
            HEFEST_CLIPBOARD="memory",
            HEFEST_LOG="hefest_keys=debug",
            HEFEST_CONFIG_DIR=os.path.join(self.root, "cfg"),
            HEFEST_DATA_DIR=os.path.join(self.root, "data"),
            HEFEST_STATE_DIR=os.path.join(self.root, "state"),
            HEFEST_BRAIN_DIR=os.path.join(self.root, "brain"),
            SHELL="/bin/sh",
        )
        for k in ("TERM_PROGRAM", "KITTY_WINDOW_ID"):
            env.pop(k, None)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(ws)
            os.execve(binary, [binary], env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 140, 0, 0))
        self.out = bytearray()

    def pump(self, seconds: float) -> None:
        end = time.time() + seconds
        while time.time() < end:
            r, _, _ = select.select([self.fd], [], [], 0.02)
            if r:
                try:
                    self.out.extend(os.read(self.fd, 65536))
                except OSError:
                    return

    def send(self, data: bytes, wait: float = 0.25) -> None:
        try:
            os.write(self.fd, data)
        except OSError:
            return  # it has quit already (ctrl+q is one of the keys)
        self.pump(wait)

    def quit(self) -> str:
        """Leaves cleanly (so the log is flushed) and returns the log."""
        for _ in range(2):
            self.send(b"\x1b", 0.2)
        self.send(b"\x11", 0.2)  # ctrl+q
        deadline = time.time() + 4
        while time.time() < deadline:
            self.pump(0.1)
            done, _ = os.waitpid(self.pid, os.WNOHANG)
            if done:
                break
        else:
            os.kill(self.pid, signal.SIGKILL)
            os.waitpid(self.pid, 0)
        os.close(self.fd)  # there are only so many terminals
        logs = glob.glob(os.path.join(self.root, "state", "logs", "hefest*"))
        text = "".join(open(p, encoding="utf-8", errors="replace").read() for p in logs)
        shutil.rmtree(self.root, ignore_errors=True)
        return text


def run(binary, fakebin, seq, cmd, kitty, from_terminal, slow=1):
    keys = [parse_key(k) for k in seq.split(" ")]
    data = [encode(k, kitty) for k in keys]
    if any(d is None for d in data):
        return (seq, cmd, kitty, from_terminal, "n/a", "")
    f = Hefest(binary, kitty, fakebin)
    f.pump(1.2 * slow)
    if from_terminal:
        f.send(b"\x1dt", 1.0 * slow)  # ctrl+] t: a terminal pane, focused
    for d in data:
        f.send(d, 0.2 * slow)
    f.pump(0.4 * slow)
    log = f.quit()
    ran = re.findall(r"hefest_keys: (.+?) ran ([\w.]+)", log)
    # The setup key (ctrl+] t) and the closing ctrl+q are logged too: look past them.
    if from_terminal and ran and ran[0][1] == "terminal.new":
        ran = ran[1:]
    hit = [r for r in ran if r[1] == cmd]
    if hit:
        return (seq, cmd, kitty, from_terminal, "ok", "")
    other = [r[1] for r in ran if r[1] != "app.quit"]
    return (seq, cmd, kitty, from_terminal, "missed", ", ".join(other) or "nothing")


def main() -> int:
    binary = os.path.abspath(sys.argv[1])
    only = sys.argv[2] if len(sys.argv) > 2 else ""
    fakebin = tempfile.mkdtemp(prefix="hefest-keys-bin-")
    for name in ("claude", "copilot"):
        p = os.path.join(fakebin, name)
        with open(p, "w") as f:
            f.write("#!/bin/sh\necho fake $0\nsleep 30\n")
        os.chmod(p, 0o755)

    jobs = []
    for seq, cmd in bindings():
        if only and only not in seq and only not in cmd:
            continue
        for kitty in (False, True):
            for from_terminal in (False, True):
                jobs.append((seq, cmd, kitty, from_terminal))
    with concurrent.futures.ThreadPoolExecutor(max_workers=12) as pool:
        results = list(pool.map(lambda j: run(binary, fakebin, *j), jobs))
    # On a busy computer a key can come before Hefest is ready: once more, alone and slower.
    for i, job in enumerate(jobs):
        to_pane = job[3] and not reserved_in_terminal(parse_key(job[0].split(" ")[0]))
        if results[i][4] == "missed" and not to_pane:
            print(f"missed at first, ran {results[i][5]}: {job}")
            results[i] = run(binary, fakebin, *job, slow=3)
    shutil.rmtree(fakebin, ignore_errors=True)

    failures = 0
    rows = {}
    for seq, cmd, kitty, term, status, info in results:
        first = parse_key(seq.split(" ")[0])
        if status == "n/a":
            cell = "n/a"
        elif status == "ok":
            cell = "ok"
        elif term and not reserved_in_terminal(first):
            cell = "to pane"  # by design: the program in the pane gets it
        else:
            cell = f"FAIL ({info})"
            failures += 1
        rows.setdefault((seq, cmd), {})[(kitty, term)] = cell
    w = max(len(s) for s, _ in rows) + 2
    c = max(len(c) for _, c in rows) + 2
    print(f"{'key':<{w}}{'command':<{c}}{'legacy':<10}{'legacy/term':<14}{'kitty':<10}{'kitty/term'}")
    for (seq, cmd), r in rows.items():
        cells = [r.get((False, False)), r.get((False, True)), r.get((True, False)), r.get((True, True))]
        print(f"{seq:<{w}}{cmd:<{c}}{cells[0]:<10}{cells[1]:<14}{cells[2]:<10}{cells[3]}")
    print()
    print("ALL KEYS WORK" if failures == 0 else f"{failures} FAILED")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
