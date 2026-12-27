// Runs a project's own ESLint and Prettier as a language server over stdin and stdout.
// Hefest starts it with `node -e`, so nothing has to be installed next to them.
"use strict";
const fs = require("fs");
const path = require("path");
const { createRequire } = require("module");
const { fileURLToPath } = require("url");

const off = new Set(process.argv.slice(1));
// Configs and plugins may print; only messages may go to stdout.
const send = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write.bind(process.stderr);

const docs = new Map();
const reply = (message) => {
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
  send(`Content-Length: ${body.length}\r\n\r\n`);
  send(body);
};

// The nearest folder at or above the file's that holds one of these names.
function above(file, holds) {
  for (let dir = path.dirname(file); ; dir = path.dirname(dir)) {
    let names = [];
    try {
      names = fs.readdirSync(dir);
    } catch {}
    const name = names.find(holds);
    if (name) return { dir, file: path.join(dir, name) };
    if (dir === path.dirname(dir)) return null;
  }
}

function load(file, name) {
  if (off.has(`no-${name}`)) return null;
  try {
    return createRequire(file)(name);
  } catch (e) {
    if (e.code === "MODULE_NOT_FOUND" && e.message.includes(`'${name}'`)) return null;
    throw e;
  }
}

const FLAT = /^eslint\.config\.[cm]?[jt]s$/;
const OLD = /^\.eslintrc(\.(c?js|ya?ml|json))?$/;
const SCRIPT = /\.[cm]?jsx?$/;
const TYPED = /\.[cm]?tsx?$/;

// ESLint for a file, or null when the project does not lint it.
async function eslint(file, fix) {
  const module = load(file, "eslint");
  if (!module) return null;
  const major = Number(module.ESLint.version.split(".")[0]);
  const flat = major >= 8 && above(file, (n) => FLAT.test(n));
  const old = !flat && major < 10 && above(file, (n) => OLD.test(n) || inPackage(file, n));
  const config = flat || old;
  if (!config) return null;
  // ESLint 9 and older look for the config from the folder they run in, as do plugins.
  process.chdir(config.dir);
  const ESLint = module.loadESLint
    ? await module.loadESLint({ useFlatConfig: Boolean(flat) })
    : module.ESLint;
  const linter = new ESLint({ cwd: config.dir, fix });
  if (await linter.isPathIgnored(file)) return null;
  if (old && !SCRIPT.test(file)) {
    // The old config takes any file; without a parser for it, it would read it as JavaScript.
    const parser = String((await linter.calculateConfigForFile(file)).parser || "");
    const own = TYPED.test(file) ? /typescript|babel|vue/ : /vue|svelte|html|template|json/;
    if (!own.test(parser)) return null;
  }
  return linter;
}

function inPackage(file, name) {
  if (name !== "package.json") return false;
  const found = above(file, (n) => n === name);
  try {
    return "eslintConfig" in JSON.parse(fs.readFileSync(found.file, "utf8"));
  } catch {
    return false;
  }
}

const first = (e) => String((e && e.message) || e).trim().split("\n")[0];

async function lint(file, text) {
  let found;
  try {
    const linter = await eslint(file, false);
    if (!linter) return [];
    found = await linter.lintText(text, { filePath: file });
  } catch (e) {
    const start = { line: 0, character: 0 };
    const message = `ESLint could not run: ${first(e)}`;
    return [{ range: { start, end: start }, severity: 2, source: "eslint", message }];
  }
  return found
    .flatMap((r) => r.messages)
    .filter((m) => m.ruleId || m.fatal || !/^File ignored/.test(m.message))
    .map((m) => {
      const start = { line: Math.max((m.line || 1) - 1, 0), character: Math.max((m.column || 1) - 1, 0) };
      const end = m.endLine
        ? { line: m.endLine - 1, character: Math.max((m.endColumn || 1) - 1, 0) }
        : start;
      return {
        range: { start, end },
        severity: m.severity === 2 ? 1 : 2,
        source: "eslint",
        code: m.ruleId || undefined,
        message: m.message,
      };
    });
}

async function fix(file, text) {
  const linter = await eslint(file, true);
  if (!linter) throw new Error("ESLint does not check this file");
  const [result] = await linter.lintText(text, { filePath: file });
  return result && result.output !== undefined ? result.output : text;
}

async function format(file, text) {
  const prettier = load(file, "prettier");
  if (!prettier) throw new Error("this project has no Prettier");
  const list = above(file, (n) => n === ".prettierignore");
  const info = await prettier.getFileInfo(file, { ignorePath: list ? list.file : undefined });
  if (info.ignored) throw new Error(".prettierignore leaves this file out");
  // Without the cache a changed config counts at once.
  if (prettier.clearConfigCache) await prettier.clearConfigCache();
  const options = await prettier.resolveConfig(file, { editorconfig: true });
  if (!info.inferredParser && !(options && options.parser)) {
    throw new Error("Prettier does not know this kind of file");
  }
  return prettier.format(text, { ...options, filepath: file });
}

// One job at a time: tools look at the folder they run in.
let last = Promise.resolve();
const queue = (job) => (last = last.then(job, job));

function check(uri, wait) {
  const doc = docs.get(uri);
  if (!doc) return;
  clearTimeout(doc.timer);
  doc.timer = setTimeout(() => {
    queue(async () => {
      const { version, text } = doc;
      if (docs.get(uri) !== doc) return;
      const diagnostics = await lint(doc.file, text);
      // A newer text has its own check under way.
      if (docs.get(uri) !== doc || doc.version !== version) return;
      reply({ method: "textDocument/publishDiagnostics", params: { uri, version, diagnostics } });
    }).catch(() => {});
  }, wait);
}

function rewrite(message, tool) {
  const doc = docs.get(message.params.textDocument.uri);
  queue(async () => {
    try {
      if (!doc) throw new Error("the file is not open");
      const { text } = doc;
      const after = await tool(doc.file, text);
      const end = { line: text.split("\n").length, character: 0 };
      const range = { start: { line: 0, character: 0 }, end };
      reply({ id: message.id, result: after === text ? [] : [{ range, newText: after }] });
    } catch (e) {
      reply({ id: message.id, error: { code: -32803, message: first(e) } });
    }
  });
}

function on(message) {
  const p = message.params || {};
  const uri = p.textDocument && p.textDocument.uri;
  switch (message.method) {
    case "initialize": {
      const capabilities = { textDocumentSync: { openClose: true, change: 1, save: true } };
      capabilities.documentFormattingProvider = !off.has("no-prettier");
      return reply({ id: message.id, result: { capabilities } });
    }
    case "textDocument/didOpen": {
      const { version, text } = p.textDocument;
      docs.set(uri, { file: fileURLToPath(uri), version, text });
      return check(uri, 0);
    }
    case "textDocument/didChange": {
      const doc = docs.get(uri);
      if (!doc) return;
      doc.version = p.textDocument.version;
      doc.text = p.contentChanges[p.contentChanges.length - 1].text;
      return check(uri, 300);
    }
    case "textDocument/didSave":
      return check(uri, 0);
    case "textDocument/didClose": {
      const doc = docs.get(uri);
      if (doc) clearTimeout(doc.timer);
      return docs.delete(uri);
    }
    case "textDocument/formatting":
      return rewrite(message, format);
    case "hefest/fix":
      return rewrite(message, fix);
    case "shutdown":
      return reply({ id: message.id, result: null });
    case "exit":
      return process.exit(0);
    default:
      if (message.id !== undefined && message.method) {
        reply({ id: message.id, error: { code: -32601, message: "not supported" } });
      }
  }
}

process.on("unhandledRejection", () => {});
let input = Buffer.alloc(0);
process.stdin.on("data", (chunk) => {
  input = Buffer.concat([input, chunk]);
  for (;;) {
    const head = input.indexOf("\r\n\r\n");
    if (head < 0) return;
    const length = /content-length: *(\d+)/i.exec(input.toString("latin1", 0, head));
    const from = head + 4;
    const to = from + Number(length ? length[1] : 0);
    if (input.length < to) return;
    const body = input.toString("utf8", from, to);
    input = input.subarray(to);
    let message = null;
    try {
      message = JSON.parse(body);
    } catch {}
    if (message) on(message);
  }
});
process.stdin.on("end", () => process.exit(0));
