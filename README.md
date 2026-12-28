<p align="center">
  <img src="desktop/assets/app/app-icon.svg" width="128" alt="The Hefest logo: an H cut from one block of hot metal">
</p>

<h1 align="center">Hefest</h1>

<p align="center">
  <b>A cockpit for coding agents.</b><br>
  Run Claude Code, Codex, Copilot and Kiro side by side, see who needs you, and check what they changed.
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="docs/GUIDE.md">Guide</a> ·
  <a href="https://github.com/illindima/hefest/releases/latest">Download</a>
</p>

![Three tasks at once in one window. In front is one that is done: its agent, and beside it what it changed. Below, each task has a card, and one of them asks whether it may run the tests](docs/images/app-parallel.png)

Agents write code fast. What takes your time now is everything around it: noticing that one is stuck on a
question, reading what it changed, keeping two of them out of each other's way. Hefest is one window for that,
with your files, an editor, terminals and git beside the agents.

It comes as an **app** for macOS and Windows, and as a **terminal program** for macOS, Windows and Linux. Both do
the same work.

## How it works

1. **Open a folder**, or several.
2. **Start a session** and say what it is for: "Quiet Fridays". It gets its own branch and its own copy of the files (a git
   worktree), and an agent starts there.
3. **Start the next one.** They work at the same time, without touching each other's files. Each has a card at the bottom of
   the window.
4. **Answer when a card turns amber.** The agent waits for you. The card shows what it wants to run, and you allow it once
   or say no, right there.
5. **Read what changed**, line by line, comment on it, and commit or merge what is good.

The agents are the real programs, each in its own terminal with its full interface and your own login. Hefest
starts them, watches how they are doing, and shows it. Close Hefest and they work on; open it again and
everything is where you left it.

## Three ways to work

Switch between them at any time, from the title bar. Nothing closes, and every feature is in all three.

| Mode | For | What you see |
|---|---|---|
| **Solo** | you and an agent | your files, the editor and an agent, side by side |
| **Parallel** | several tasks at once | one session in front, and a card for each of the others (the picture above) |
| **Crew** | several agents on one task | a pane for each agent, and beside them what they made together |

**Crew** answers "what did they do?" in one place: what you asked each one, what it answered, which agent changed
which file, and whether the tests pass.

![Crew mode: three agents on one task, each in its own pane, one of them asking whether it may run the tests. On the right is their result: what was asked, the answers, and the changes](docs/images/app-crew.png)

**Solo** is the quiet one:

![Solo mode: the files, the editor and an agent side by side](docs/images/app-solo.png)

## What you can do

### See who needs you

Every agent says whether it is working, done, or waiting for you, on its tab, on its card and in the title bar. If you
are in another program, the app sends a notification, and you can answer from there. A request is always shown word for word.
What cannot be shown in full can only be allowed in the agent's own terminal.

![Two agents side by side. One is done, the other asks whether it may run the tests, with the buttons Allow once and Deny](docs/images/app.png)

### Check their work

Old and new side by side, with the changed words marked. Comment on a line and it goes to the agent that wrote it.
Stage a file, a block or single lines, look through the history, see who last changed a line, solve conflicts. An agent can
write the commit message for you to read and change.

You can also give a project a test command: an agent that wants to stop while the tests fail is sent back to work, up to three
times.

![A change in the app: the old file beside the new one, with the changed words marked](docs/images/app-diff.png)

### Agree on it first

For bigger things, ask for a **spec**. An agent reads your code and writes one page about what will work when it is
done, with its questions on it. You answer with a click, comment where you disagree, and press **Build it**. Afterwards the
same page shows which points a test proves and which not.

![Two specs with their agents. One is built: two of its points are proven by tests, one has no test, and one fails](docs/images/app-spec.png)

### Work on several repositories

Open the web app and its API together. The file tree, search and the agents' result cover all of them, while every repository
keeps its own branch, changes and commit message. A new session asks which of them it is about.

![Two repositories in one window: the changes of each on the left, and one search through both on the right](docs/images/app-repos.png)

### Keep an eye on every branch

All worktrees on one page: who works there, what changed, what was not pushed, and whether it would merge cleanly,
before you try. An agent about to change a file that another branch changed as well is told first.

![The worktrees of two repositories as cards, each with its last commit, its changes, and whether it merges cleanly](docs/images/app-worktrees.png)

### Start from a task

Your project's own tasks and those from Jira, Azure DevOps, GitHub, GitLab or Linear, in one list. Start an agent on
one: the task is put into its prompt, for you to read before you send it.

![The tasks of a project and of a Jira project in one list, and one of them open with its description](docs/images/app-tasks.png)

### And also

- **An editor that knows your code:** completion, errors as you type, go to definition, and running and testing
  projects, for the language servers you have. [More](docs/GUIDE.md#errors-and-warnings)
- **Search** in all files as you type, in a popup or in a pane of its own. [More](docs/GUIDE.md#search)
- **A memory for your agents:** decisions, conventions and gotchas as Markdown notes that Claude Code looks up before a
  task and adds to after it. [More](docs/GUIDE.md#second-brain)
- **Talking instead of typing:** dictate a prompt, or have a spoken conversation with Claude Code.
  [More](docs/GUIDE.md#talking-to-them)
- **A computer that stays awake** while an agent works. [More](docs/GUIDE.md#staying-awake)
- **Previews** of Markdown, pictures, SVG and PDF, and thirteen **themes**, light and dark.

## In your terminal

The same Hefest without a window, for a terminal you already live in, or a computer you reach over SSH. Everything has a key, and
`ctrl+p` finds every command by its name.

![Hefest in a terminal: the files, the editor and two agents, one done and one waiting for permission to run the tests](docs/images/tui.png)

## Install

**macOS and Linux**

```sh
curl -fsSL https://github.com/illindima/hefest/releases/latest/download/install.sh | sh
```

**Windows** (PowerShell)

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/illindima/hefest/releases/latest/download/install.ps1 | iex"
```

You also need `git` and at least one agent: [Claude Code](https://claude.com/claude-code),
[Codex CLI](https://github.com/openai/codex), [Copilot CLI](https://github.com/github/copilot-cli) or
[Kiro CLI](https://kiro.dev/cli). Then:

```sh
hefest ui ~/code/my-project   # the app (macOS and Windows); the first time, this downloads it
hefest ~/code/my-project      # the same folder in your terminal
hefest update                 # the newest version of both
```

## Good to know

- **No account.** Your agents use your own logins and talk to their own services. Hefest looks for new versions at
  github.com, which you can turn off, and talks to a task tracker only if you connect one.
- **Folders you do not trust stay quiet.** Nothing a project brings along runs by itself before you say that you trust it.
  [More](docs/GUIDE.md#trusting-a-folder)
- **What has been tried:** Claude Code and Codex with the real programs; Copilot, Kiro and the task trackers so far only
  with stand-ins that follow their documentation. The Windows app is built and tested automatically, but has not been
  used much yet. If something is wrong, **Report a problem…** shows you everything it would send before it does.
- **The pictures** show demo projects, with scripted agents in the place of real ones. A real Claude Code or Codex shows its own
  interface there.

## Learn more

- [The guide](docs/GUIDE.md): every feature, key and setting
- [The app](desktop/README.md): its window, shortcuts and settings
- [Plugins](docs/PLUGINS.md): add a language, or write a plugin
- [What is done and what is next](docs/ROADMAP.md)
- [Working on Hefest itself](docs/DEVELOPING.md): the source, building and testing

## The name

*Hefest* (Гефест) is Hephaestus, the Greek god of the forge, as he is spelled in Ukrainian. In the *Iliad* he works
with golden helpers who think, speak and know their craft: the first AI agents, in a myth from almost three thousand
years ago.

## License

[PolyForm Noncommercial 1.0.0](LICENSE): free for any noncommercial purpose, such as hobby projects, study and
research, and for charities, schools and government institutions. Commercial use needs a license of its own from
the author, and those are not on sale yet. Everything up to and including v0.8.0 was published under the MIT license and
stays under it.
