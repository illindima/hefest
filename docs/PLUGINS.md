# Plugins

What Hefest knows about a language or a tool is written in a plugin: a folder with a
`plugin.yaml`. Rust, TypeScript, Python, .NET and the rest are plugins too, in
[`shared/core/languages/`](../shared/core/languages), and come with Hefest. A plugin can add

- **language servers**, formatters and linters,
- **running, testing and building** a kind of project,
- **agents** to start, and
- **commands** for the palette.

It is a settings file, so it works the same in the terminal version and the app. It cannot
draw anything of its own, and none of its code runs inside Hefest.

## Using plugins

```sh
hefest plugin                      # what is there, built in and installed
hefest plugin add owner/repository # from GitHub
hefest plugin update               # the newest version of all, or of one: update NAME
hefest plugin remove NAME
```

`add` also takes any `https://` address of a git repository, a folder inside one on GitHub
(`https://github.com/owner/repository/tree/main/folder`), and a folder on your computer. It
needs `git`.

**Before anything is installed or updated**, Hefest shows every program the plugin may run, the
settings it passes to them, and in an update which files changed, and asks. Installing runs
nothing. Afterwards a plugin's programs run with your rights, like any program you start, so add
only plugins whose author you trust. Only `plugin.yaml` and the files it names are kept, in
`plugins/` in Hefest's data folder (`hefest --print-paths` names it).

An installed plugin takes the place of a built-in one of the same name. To leave plugins out:

```yaml
plugins:
  off: [eslint-prettier]
```

The app follows changes at once; a terminal Hefest does at its next start.

## Writing one

Make a folder with a `plugin.yaml`, and try it with `hefest plugin add ./folder`. After a
change, `hefest plugin update` takes the folder's new version. To share it, put it on GitHub.

```yaml
name: cargo                    # lowercase letters, digits and -
description: Running, testing and building Rust programs
```

A key Hefest does not know is left out, and `add` says so.

### Servers

```yaml
servers:
  - languages: [vue]           # as the status bar names them, in lowercase
    run:
      - command: vue-language-server
        args: [--stdio]
        from: either
        install: npm i -g @vue/language-server
```

The first program of `run` that is there is used.

| In `run` | |
|---|---|
| `command`, `args` | the program and its arguments |
| `from` | `path` (the default), `project` (`node_modules/.bin` or the virtual environment, in the file's folder or above it), or `either`, the project's first |
| `install` | commands that install it for the user, one or a list: `[brew install x, scoop install x]`. The first whose own program is there is offered, and run in a terminal after a click |
| `add` | for a tool of the project: commands that add it there, as in `needs` below. Only offered in folders the user trusts |
| `how` | the address of a page that says how to get it, for where none of these can run |
| `absent` | for a program that can be there without the server, such as rustup's: what it says then when it starts |
| `when`, `unless` | conditions, below |
| `untrusted` | `true` for a server that only reads the project's files and never runs its code or settings: it also starts, from `path`, in a folder the user does not trust |
| `ask` | `true` for a server that sends problems only to clients that ask for them |

| In a server | |
|---|---|
| `id` | makes it a tool that runs **besides** the language's own server, such as a linter. Without it, it is the language's own server, of which a file has one. The name is also its key in `lsp.servers` in `config.yaml` |
| `name` | for messages |
| `when` | conditions, below |
| `replaces` | languages whose own server is not needed beside it: it runs if it is there, and nothing is said if it is not |
| `formats: true` | it formats the file, before the language's own server |
| `fixer` | how it fixes what it finds: a kind of code action (`source.fixAll.ruff`), or a request of its own (`tool/fix`) |
| `settings` | its settings, by the section it asks for; `"{python}"` is the virtual environment's Python |
| `modules` | npm packages; `{modules}` in `args` becomes the `node_modules` folders that have them |
| `missing` | for a tool (a server with an `id`): what is missing without it, such as "Angular templates are not checked". Without it nothing is said |
| `needs` | what a project needs before the server can check it, below |

**Conditions** look for something in the file's folder or the nearest one above it. All of them
have to hold.

```yaml
when:
  - {has: [angular.json, node_modules/@angular/core]}         # one of these
  - {has: node_modules/typescript/lib, without: tsserver.js}  # and this is not inside
  - {near: program, has: lib}                                 # around the program instead
```

**What a project needs:** without its packages or build settings, a server reports errors the code
does not have. `needs` is a list; the nearest folder with one of `files` counts.

```yaml
needs:
  - files: [CMakeLists.txt]              # such a project; * is anything: "*.xcodeproj"
    ready: [compile_commands.json]       # one of these beside it: nothing to do
    above: true                          # or in a folder above it
    signs: [pp_file_not_found]           # only if the server reports one of these codes
    make:                                # Hefest gets the settings, in a folder of its own
      - {file: CMakeLists.txt, command: cmake, args: [-S, "{folder}", -B, "{made}"]}
    args: ["--compile-commands-dir={made}"]   # what the server is told then
    missing: this project has no compile_commands.json
  - files: package.json
    holds: '"dependencies"'              # only if the file has this (a regular expression)
    ready: node_modules
    codes: ["2307"]                      # only problems with these codes are false
    install:                             # offered to the user; the first that fits
      - {has: pnpm-lock.yaml, run: pnpm install}
      - {run: npm install}
    missing: its packages are not installed
```

`{major:package}` in the commands of `add` becomes the major version of an npm package the project uses.

`{made:relative}` is the same folder as seen from the opened one, and `once: true` is for a server
that reads `ready` only when it starts. `command: xcodebuild` without `args` is Hefest's own way with
Xcode projects. What `make` runs is only run in folders the user trusts, and shown with the other
programs when a plugin is installed.

**Its own code:** an argument `"{text:server.js}"` becomes the text of the file `server.js` in the
plugin's folder, for `node -e` or `python3 -c`. The `eslint-prettier` plugin works like that.

### Projects

```yaml
projects:
  - files: [Cargo.toml]        # each one is a project; * is anything: "*.csproj"
    flags:
      crate:                   # yes for a file with a [package]
        - {own: '(?m)^\s*\[package\]'}
    tasks:
      - {do: run, when: [crate], title: "Run {folder}", detail: "{path}", command: "cargo run --manifest-path {path}"}
      - {do: test, when: [crate], title: "Test {folder}", detail: "{path}", command: "cargo test --manifest-path {path}"}
      - {do: build, for: workspace, files: [Cargo.toml], title: Build everything, command: "cargo build --manifest-path {path}"}
```

`F5` offers what there is to `run`, `shift+F5` what to `test`; the project of the file in front
comes first. With one thing to do, it starts at once.

**Flags** tell projects apart. The first rule that fits decides; with `is: false` it says no, and
without a rule that fits it is no. In a rule, all that is given has to fit. The patterns are
[regular expressions](https://docs.rs/regex/latest/regex/#syntax) that take upper and lower case
as the same.

| In a rule | |
|---|---|
| `own` | found in the project's file |
| `around` | found in the nearest file named by `around` (next to `files`), such as `Directory.Build.props` |
| `name` | found in the project's name |
| `file`, `has` | the opened folder has this file, and this is found in it |

`comments: ["<!--", "-->"]` next to `files` says what to skip in them.

| In a task | |
|---|---|
| `do` | `run`, `test` or `build` |
| `for` | `project` (the default), `test` or `class` (the one at the cursor), `workspace` (the file named in `files` around the one in front, else the outermost), or `file` (the file in front, if it is in no project) |
| `when`, `unless` | flags the project has, or has not |
| `several: true` | only with more than one such project |
| `enough: true` | the tasks after it are not offered when this one is |
| `title`, `detail` | for the list |
| `command` | one line, typed into a terminal in the opened folder |

They can use `{path}` (from the opened folder), `{name}` (without its ending) and `{folder}`; for a
test also `{test}`, `{class}` (in full) and `{short}` (its last part). Hefest puts quotes around a
name in a command where it needs them, and leaves the task out if a shell could take the name for
more than a name.

**The test at the cursor** is found with a [tree-sitter
query](https://tree-sitter.github.io/tree-sitter/using-parsers/queries/1-syntax.html):

```yaml
    tests:                     # next to files
      language: rust
      between: "::"            # between spaces and classes
      nested: "::"             # between a class and one inside it
      query: |
        ((attribute_item (attribute (identifier) @_a))
         . (function_item name: (_) @test.name) @test
         (#eq? @_a "test"))
        (mod_item name: (_) @class.name) @class
```

`@test` is the test, `@class` what groups tests, and `@space` what that is in, each with its `.name`;
`@file.name` is a space for the whole file. A test needs a class around it only if the command
uses one.

### Agents and commands

```yaml
agents:
  aider:
    command: aider
    args: [--no-auto-commits]

commands:
  - title: "Rust: update the dependencies"
    description: Writes a new Cargo.lock.
    run: cargo update          # one line, typed into a terminal
```

An agent in the user's `config.yaml` goes before a plugin's of the same name.

## A built-in plugin

It is a folder in `shared/core/languages/`, and a line in the `built_in!` list in
`shared/core/src/plugin/mod.rs`. A file's servers start in the order of that list.
