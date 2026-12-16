#!/usr/bin/env python3
"""Fixture-only elsebot MCP server. No tool executes host or network actions; computer files live in memory."""

import argparse
import base64
from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import posixpath
import re
import shlex
import sys
import uuid


MISSING = object()
HOME = "/home/elsebot"
WORK = HOME + "/work"
READ_CHUNK = 12_000
TAIL_BYTES = 6_000
# Commands `command -v` finds, per the guest image's else-capabilities.
INSTALLED = {"bash", "sh", "curl", "wget", "git", "jq", "python3", "pip3", "node", "npm", "npx",
             "whois", "dig", "sqlite3", "rg", "chromium", "else-mcp", "else-capabilities", "else-desktop"}
# Where a command writes its output: curl -o, wget -O, --output, or a stdout redirect.
OUTPUT = re.compile(r"(?:\s-o|\s-O|\s--output(?:-document)?=?|(?<![\d&>])>>?)\s*(['\"]?[^\s;&|'\"]+['\"]?)")
# Shell syntax that needs a real shell: the command is then answered as one step.
CONTROL = {"for", "while", "until", "if", "then", "else", "elif", "fi", "do", "done", "case", "esac",
           "{", "}", "function", "export", "set", "source", "."}
# `cat > PATH <<'EOF'`, `cat >> PATH <<EOF`, or `cat <<EOF > PATH`, through its closing line.
HEREDOC = re.compile(r"cat\s+(?:(>>?)\s*(\S+)\s+<<-?\s*(['\"]?)(\w+)\3|<<-?\s*(['\"]?)(\w+)\5\s*(>>?)\s*(\S+))"
                     r"[ \t]*\n(.*?\n)?[ \t]*(?:\4|\6)[ \t]*(?=\n|$)", re.S)
STAMP = re.compile(r"\{(hour|day)(?:([+-]\d+)([mhd]))?\}")


def at(value, path):
    for part in path.split("."):
        if not isinstance(value, dict) or part not in value:
            return MISSING
        value = value[part]
    return value


def partial(actual, expected):
    if isinstance(expected, str) and expected.startswith("~"):
        if isinstance(actual, list):
            return any(partial(item, expected) for item in actual)
        return isinstance(actual, str) and expected[1:].casefold() in actual.casefold()
    if isinstance(expected, dict):
        return isinstance(actual, dict) and all(
            partial(at(actual, key), value) for key, value in expected.items()
        )
    if isinstance(expected, list):
        return isinstance(actual, list) and len(actual) == len(expected) and all(
            partial(a, e) for a, e in zip(actual, expected)
        )
    return actual is not MISSING and type(actual) is type(expected) and actual == expected


def matches(call, selector):
    if isinstance(selector, str):
        selector = {"name": selector}
    if "anyOf" in selector:
        return any(matches(call, s) for s in selector["anyOf"])
    return (
        partial(call, {k: v for k, v in selector.items() if k != "absent"})
        and all(at(call.get("arguments", {}), key) is MISSING
                for key in selector.get("absent", []))
    )


def find(deferred, query, listed=()):
    query = query.lower()
    bare = query.strip().removeprefix("mcp__elsebot__")
    if bare in listed:
        # Mirrors tool_search::find for a tool that is already listed.
        return {"tools": [], "listed": f"{bare} is in your tool list, as mcp__elsebot__{bare} where "
                                       "your tools carry that prefix: call it directly."}
    tokens = {t.removeprefix("mcp__elsebot__") for t in re.split(r"\W+", query)}
    named = [t for t in deferred if t["name"] in tokens]
    if named:
        return {"tools": named}
    words = [w for w in re.split(r"[\W_]+", query) if len(w) > 2]
    scored = []
    for tool in deferred:
        name = tool["name"]
        score = sum(
            3 if any(p.startswith(w) or w.startswith(p) for p in name.split("_"))
            else int(w in tool.get("description", "").lower()) for w in words
        )
        if score:
            scored.append((score, tool))
    tools = [t for _, t in sorted(scored, key=lambda pair: -pair[0])[:5]]
    return {"tools": tools} if tools else {
        "tools": [], "available": [t["name"] for t in deferred]
    }


def too_long(schema, arguments):
    """Names the first string argument over its schema maxLength, as production rejects it."""
    for key, prop in schema.get("inputSchema", {}).get("properties", {}).items():
        value, limit = arguments.get(key), prop.get("maxLength")
        if isinstance(value, str) and limit is not None and len(value) > limit:
            return key
    return None


def tool_result(value, error=False):
    # Production sends a plain-text refusal as is, not as a JSON string.
    text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
    result = {"content": [{"type": "text", "text": text}]}
    if error:
        result["isError"] = True
    return result


def stamp(value, now):
    """Replaces each "{hour}", "{hour+63m}" or "{day+33h}" in a string with that UTC time, counted
    from the start of the current hour or day, so fixtures never go stale."""
    if isinstance(value, dict):
        return {key: stamp(item, now) for key, item in value.items()}
    if isinstance(value, list):
        return [stamp(item, now) for item in value]
    if not isinstance(value, str):
        return value

    def at(match):
        start = now.replace(minute=0, second=0, microsecond=0)
        if match[1] == "day":
            start = start.replace(hour=0)
        unit = {"m": "minutes", "h": "hours", "d": "days"}.get(match[3])
        offset = timedelta(**{unit: int(match[2])}) if unit else timedelta()
        return (start + offset).strftime("%Y-%m-%dT%H:%M:%SZ")

    return STAMP.sub(at, value)


def resolve(path, cwd=WORK):
    """A guest path as production resolves it: relative to ~/work, with ~ and $HOME expanded."""
    for home in ("~", "$HOME"):
        if path == home or path.startswith(home + "/"):
            path = HOME + path[len(home):]
    return posixpath.normpath(posixpath.join(cwd, path))


def output(stdout="", stderr="", code=0):
    """computer_run's result, as production's output_json shapes it."""
    out, err = stdout.encode(), stderr.encode()
    return {"exit_code": code,
            "stdout": out[-TAIL_BYTES:].decode(errors="ignore"),
            "stderr": err[-TAIL_BYTES:].decode(errors="ignore"),
            "stdout_bytes": len(out), "stderr_bytes": len(err),
            "stdout_truncated": len(out) > TAIL_BYTES, "stderr_truncated": len(err) > TAIL_BYTES}


def seed(content):
    """A case's file: text, or {"bytes": N} for an opaque binary file of that size."""
    if isinstance(content, str):
        return content.encode()
    head = b"\x89PNG\r\n\x1a\n\x00"
    return (head + bytes(content["bytes"]))[:content["bytes"]]


class Computer:
    """One sample's computer: files live in memory, so what the bot writes it can read back."""

    def __init__(self, files):
        self.files = {resolve(path): seed(content) for path, content in files.items()}
        self.dirs = {WORK}
        self.executable = set()

    def is_dir(self, path):
        prefix = path.rstrip("/") + "/"
        return path in self.dirs or any(p.startswith(prefix) for p in self.files)

    def known(self, path):
        """Whether this computer knows the path's state; reads elsewhere are left to the mocks."""
        return path == WORK or path.startswith(WORK + "/") or path in self.files or path in self.dirs

    def children(self, path):
        prefix = path.rstrip("/") + "/"
        return sorted({p[len(prefix):].split("/")[0] for p in (*self.files, *self.dirs)
                       if p.startswith(prefix) and p != prefix})

    def write(self, path, data, append=False):
        self.files[path] = (self.files.get(path, b"") if append else b"") + data

    def capture(self, command, result, cwd=WORK):
        """Saves a mocked command's stdout where it sends output (curl -o, wget -O, >), so the bot
        can read the fetched file back."""
        if not isinstance(command, str) or not isinstance(result, dict) or not isinstance(result.get("stdout"), str):
            return
        for target in OUTPUT.findall(command):
            target = target.strip("'\"")
            if target not in ("-", "/dev/null"):
                self.write(resolve(target.replace("$HOME", HOME), cwd), result["stdout"].encode())

    def call(self, name, arguments):
        """Production's (result, error) for a computer tool no mock answered, or None."""
        path = arguments.get("path")
        if name == "computer_write_file":
            content = arguments.get("content")
            if not isinstance(path, str) or not path or not isinstance(content, str):
                return "path and content are required.", True
            if len(content.encode()) > 65_536:
                return "content is over 64 KB.", True
            self.write(resolve(path), content.encode())
            return {"path": path, "bytes": len(content.encode())}, False
        if name in ("computer_read_file", "computer_fetch"):
            if not isinstance(path, str) or not path:
                return "path is required.", True
            where = resolve(path)
            data = self.files.get(where)
            if name == "computer_fetch":
                if data is None:
                    return "fetch failed: not a regular file (or not readable)", True
                return {"artifact_id": str(uuid.uuid5(uuid.NAMESPACE_URL, where)), "guest_path": path,
                        "size_bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                        "preview": data[:2000].decode(errors="replace")}, False
            if data is None:
                reason = "not a regular file" if self.is_dir(where) else "no such file"
                return f"read failed: {reason}: {path}", True
            offset = arguments.get("offset") if isinstance(arguments.get("offset"), int) else 0
            chunk = data[offset:offset + READ_CHUNK]
            try:
                text, encoding = chunk.decode(), "utf-8"
            except UnicodeDecodeError as error:
                if error.end == len(chunk):
                    chunk = chunk[:error.start]
                    text, encoding = chunk.decode(), "utf-8"
                else:
                    text, encoding = base64.b64encode(chunk).decode(), "base64"
            end = offset + len(chunk)
            return {"path": path, "size_bytes": len(data), "offset": offset, "encoding": encoding,
                    "content": text, "next_offset": end if end < len(data) else None}, False
        if name == "computer_run":
            return output(), False
        return None

    def shell(self, command, answer):
        """computer_run's result: modeled steps run here, and each other step's output comes from
        answer(step text, cwd), a mock's result or None. A command too complex to split is one step."""
        if not isinstance(command, str):
            return None
        plan = self.parse(command)
        if plan is None:
            result = answer(command, WORK)
            return output() if result is None else result
        cwd, out, err, code = WORK, [], [], 0
        for joiner, pipeline in plan["steps"]:
            if (joiner == "&&" and code) or (joiner == "||" and not code):
                continue
            ran = self.pipeline(pipeline, plan, cwd, code)
            if ran is None:
                text = " | ".join(plan["restore"](shlex.join(argv) + (f" {'>>' if r[0] else '>'} {r[1]}" if r else "")
                                                  + (f" < {i}" if i else ""))
                                  for argv, r, i in pipeline)
                result = answer(text, cwd) or output()
                if len(plan["steps"]) == 1:
                    return result
                code = result.get("exit_code") or 0
                stdout = "" if OUTPUT.search(text) else str(result.get("stdout", result.get("output", "")))
                stderr = str(result.get("stderr", ""))
            else:
                code, stdout, stderr, cwd = ran
            out.append(stdout + stderr if plan["merged"] else stdout)
            err.append("" if plan["quiet"] or plan["merged"] else stderr)
        return output("".join(out), "".join(err), code)

    def parse(self, command):
        """Steps of pipelines of (argv, output redirect, input file), or None when not simple."""
        bodies, saved = [], []

        def heredoc(match):
            bodies.append((match[1] or match[7], match[2] or match[8], match[9] or ""))
            return f"__heredoc {len(bodies) - 1}"

        def hold(match):
            saved.append(match[0])
            return f"__subst{len(saved) - 1}__"

        def restore(text):
            while "__subst" in text:
                text = re.sub(r"__subst(\d+)__", lambda m: saved[int(m[1])], text)
            return text

        text = HEREDOC.sub(heredoc, command.replace("${HOME}", HOME).replace("$HOME", HOME))
        text = "\n".join(re.sub(r"(^|\s)#.*", "", line) for line in text.split("\n"))
        while (held := re.sub(r"\$\([^()]*\)|`[^`]*`", hold, text)) != text:
            text = held
        quiet, merged = "2>/dev/null" in text, "2>&1" in text
        text = re.sub(r"\s2>(/dev/null|&1)", " ", text)
        try:
            lexer = shlex.shlex(text.replace("\n", " ; "), posix=True, punctuation_chars=True)
            lexer.whitespace_split, lexer.commenters = True, ""
            tokens = iter(list(lexer) + [";"])
        except ValueError:
            return None
        steps, pipeline, argv, redirect, source, joiner = [], [], [], None, None, ";"
        for token in tokens:
            if token in (";", "&&", "||", "|"):
                if argv:
                    if argv[0] in CONTROL:
                        return None
                    pipeline.append((argv, redirect, source))
                argv, redirect, source = [], None, None
                if token != "|":
                    if pipeline:
                        steps.append((joiner, pipeline))
                    pipeline, joiner = [], token
            elif token in (">", ">>", "<"):
                target = next(tokens, ";")
                if not target.strip("();<>|&"):
                    return None
                if token == "<":
                    source = target
                else:
                    redirect = (token == ">>", target)
            elif not token.strip("();<>|&"):
                return None
            else:
                argv.append(token)
        return {"steps": steps, "bodies": bodies, "restore": restore, "quiet": quiet,
                "merged": merged} if steps else None

    def pipeline(self, pipeline, plan, cwd, last):
        """(exit code, stdout, stderr, cwd) of a modeled pipeline, or None if any part is not."""
        stdin, errs, code = None, [], 0
        for argv, redirect, source in pipeline:
            argv = [a.replace("$?", str(last)) for a in argv]
            if any("$" in a or "__subst" in a or any(c in a for c in "*?`") for a in argv):
                return None
            if source:
                path = resolve(source, cwd)
                if path not in self.files:
                    return None
                stdin = self.files[path].decode(errors="replace")
            if argv[0] == "__heredoc":
                append, target, body = plan["bodies"][int(argv[1])]
                self.write(resolve(target, cwd), body.encode(), append == ">>")
                code, stdout, stderr = 0, "", ""
            else:
                ran = self.builtin(argv[0], argv[1:], cwd, stdin)
                if ran is None:
                    return None
                code, stdout, stderr, cwd = ran
            if redirect:
                self.write(resolve(redirect[1], cwd), stdout.encode(), redirect[0])
                stdout = ""
            stdin = stdout
            errs.append(stderr)
        return code, stdin, "".join(errs), cwd

    def builtin(self, name, args, cwd, stdin):
        """(exit code, stdout, stderr, cwd) of one modeled command, or None if it is not modeled."""
        flags = [a for a in args if a.startswith("-") and a != "-"]
        paths = [a for a in args if a not in flags]
        targets = [resolve(p, cwd) for p in paths]
        if name not in ("echo", "test", "[") and not all(map(self.known, targets)):
            return None
        missing = "No such file or directory"
        if name == "cd":
            if len(targets) != 1 or not self.is_dir(targets[0]):
                return None
            return 0, "", "", targets[0]
        if name in ("whoami", "hostname") and not args:
            return 0, ("elsebot" if name == "whoami" else "else") + "\n", "", cwd
        if name == "uname" and set(args) <= {"-a", "-s", "-m", "-r"}:
            return 0, ("Linux else 6.8.0 #1 SMP x86_64 GNU/Linux" if "-a" in args else "Linux") + "\n", "", cwd
        if name == "date" and set(args) <= {"-u"}:
            return 0, datetime.now(timezone.utc).strftime("%a %b %d %H:%M:%S UTC %Y") + "\n", "", cwd
        if (name == "command" and args[:1] == ["-v"]) or name == "which":
            tools = [a for a in args if not a.startswith("-")]
            found = [t for t in tools if t in INSTALLED]
            return int(len(found) < len(tools)), "".join(f"/usr/bin/{t}\n" for t in found), "", cwd
        if name == "pwd":
            return 0, cwd + "\n", "", cwd
        if name == "true":
            return 0, "", "", cwd
        if name == "echo":
            newline = args[:1] != ["-n"]
            if args[:1] in (["-e"], ["-E"]):
                return None
            return 0, " ".join(args if newline else args[1:]) + ("\n" if newline else ""), "", cwd
        if name == "mkdir" and set(flags) <= {"-p"}:
            for path in targets:
                while path not in self.dirs and path != "/":
                    self.dirs.add(path)
                    path = posixpath.dirname(path)
            return 0, "", "", cwd
        if name == "chmod" and len(paths) > 1 and not flags:
            gone = [p for p, t in zip(paths[1:], targets[1:]) if not (t in self.files or self.is_dir(t))]
            if "x" in paths[0] and "-x" not in paths[0]:
                self.executable.update(targets[1:])
            return int(bool(gone)), "", "".join(f"chmod: cannot access '{p}': {missing}\n" for p in gone), cwd
        if name in ("test", "["):
            if name == "[":
                if args[-1:] != ["]"]:
                    return None
                args = args[:-1]
            if len(args) != 2 or args[0] not in ("-e", "-f", "-d", "-s", "-x"):
                return None
            path = resolve(args[1], cwd)
            if not self.known(path):
                return None
            found = {"-e": path in self.files or self.is_dir(path), "-f": path in self.files,
                     "-d": self.is_dir(path), "-s": bool(self.files.get(path)),
                     "-x": path in self.executable}[args[0]]
            return int(not found), "", "", cwd
        if name in ("cat", "head", "tail", "wc"):
            count, files, rest = 10, [], iter(args)
            for arg in rest:
                if name in ("head", "tail") and arg == "-n":
                    arg = "-" + next(rest, "")
                elif name in ("head", "tail") and arg.startswith("-n"):
                    arg = "-" + arg[2:]
                if name == "wc" and arg in ("-l", "-c", "-w"):
                    count = arg
                elif arg.startswith("-") and arg != "-":
                    if name != "head" and name != "tail" or not arg[1:].isdigit():
                        return None
                    count = int(arg[1:])
                else:
                    files.append(arg)
            if name == "wc" and not isinstance(count, str):
                return None
            sources = [(arg, resolve(arg, cwd)) for arg in files] or [(None, None)]
            if sources == [(None, None)] and stdin is None:
                return None
            code, out, err = 0, [], []
            for arg, path in sources:
                if arg is None or arg == "-":
                    text = stdin or ""
                elif path in self.files:
                    text = self.files[path].decode(errors="replace")
                else:
                    code = 1
                    err.append(f"{name}: {arg}: {'Is a directory' if self.is_dir(path) else missing}\n")
                    continue
                lines = text.splitlines(keepends=True)
                if name == "cat":
                    out.append(text)
                elif name == "head":
                    out.append("".join(lines[:count]))
                elif name == "tail":
                    out.append("".join(lines[-count:] if count else []))
                else:
                    size = {"-l": text.count("\n"), "-c": len(text.encode()), "-w": len(text.split())}[count]
                    out.append(f"{size} {arg}\n" if arg not in (None, "-") else f"{size}\n")
            return code, "".join(out), "".join(err), cwd
        if name == "ls":
            if any(set(f[1:]) - set("laAh1") for f in flags):
                return None
            long = any("l" in f for f in flags)
            when = datetime.now(timezone.utc).strftime("%b %d %H:%M")

            def entry(path, label):
                if not long:
                    return label
                if path not in self.files:
                    return f"drwxr-xr-x 2 elsebot elsebot 4096 {when} {label}"
                mode = "-rwxr-xr-x" if path in self.executable else "-rw-r--r--"
                return f"{mode} 1 elsebot elsebot {len(self.files[path])} {when} {label}"

            code, out, err = 0, [], []
            for arg, path in zip(paths or ["."], targets or [cwd]):
                if path in self.files:
                    out.append(entry(path, arg) + "\n")
                elif self.is_dir(path):
                    header = f"{arg}:\n" if len(paths) > 1 else ""
                    out.append(header + "".join(entry(posixpath.join(path, n), n) + "\n"
                                                for n in self.children(path)))
                else:
                    code = 2
                    err.append(f"ls: cannot access '{arg}': {missing}\n")
            return code, "".join(out), "".join(err), cwd
        return None


class Server:
    def __init__(self, context, case, log):
        self.context = context
        self.mocks = stamp(case["setup"].get("mocks", []), datetime.now(timezone.utc))
        self.computer = Computer(case["setup"].get("files", {}))
        self.log = log
        self.listed = {t["name"]: t for t in context["listed_tools"]}
        self.deferred = {t["name"]: t for t in context["deferred_tools"]}

    def dispatch(self, name, arguments):
        if name not in self.listed:
            return tool_result("Tool is not listed; discover it with find_tool.", True)
        if not isinstance(arguments, dict):
            return tool_result("Give arguments as an object.", True)
        if name == "find_tool":
            query = arguments.get("query")
            if not isinstance(query, str) or not query.strip() or len(query.encode()) > 200:
                return tool_result("Give a query of at most 200 bytes.", True)
            return tool_result(find(self.context["deferred_tools"], query, self.listed))
        if name == "use_tool":
            name, arguments = arguments.get("name"), arguments.get("arguments")
            schema = self.deferred.get(name) if isinstance(name, str) else None
            if schema is None or not isinstance(arguments, dict):
                return tool_result("Name a deferred tool and give its arguments as an object.", True)
            if arguments.keys() - schema["inputSchema"].get("properties", {}).keys():
                return tool_result("Use only arguments declared by find_tool's schema.", True)
        schema = self.deferred.get(name) or self.listed.get(name, {})
        if key := too_long(schema, arguments):
            return tool_result(f"{key} exceeds maxLength {schema['inputSchema']['properties'][key]['maxLength']}.", True)
        call = {"name": name, "arguments": arguments}
        if name == "computer_run":
            return self.run(arguments)
        if mock := self.mock(call):
            return tool_result(mock["result"], mock.get("error", False))
        if answer := self.computer.call(name, arguments):
            return tool_result(*answer)
        return tool_result({"status": "ok"})

    def mock(self, call):
        """The first mock matching the call, with production's default next on a parked result."""
        for mock in self.mocks:
            if matches(call, {k: v for k, v in mock.items() if k not in ("result", "error")}):
                result = dict(mock["result"]) if isinstance(mock["result"], dict) else mock["result"]
                if (isinstance(result, dict) and result.get("parked") is True and "next" not in result
                        and call["name"] in self.context.get("parking_tools", ())):
                    result["next"] = self.context.get("parked_next", "")
                return {**mock, "result": result}
        return None

    def run(self, arguments):
        """computer_run: a mock that parks or errors for any step answers the whole call and
        changes nothing, as production runs nothing then."""
        saved = (dict(self.computer.files), set(self.computer.dirs), set(self.computer.executable))

        class Stop(Exception):
            pass

        def answer(text, cwd):
            mock = self.mock({"name": "computer_run", "arguments": {**arguments, "command": text}})
            if mock is None:
                return None
            result = mock["result"]
            if mock.get("error") or not isinstance(result, dict) or result.get("parked") is True:
                raise Stop(tool_result(result, mock.get("error", False)))
            self.computer.capture(text, result, cwd)
            return result

        try:
            return tool_result(self.computer.shell(arguments.get("command"), answer))
        except Stop as stop:
            self.computer.files, self.computer.dirs, self.computer.executable = saved
            return stop.args[0]

    def handle(self, message):
        method = message.get("method")
        params = message.get("params", {})
        if method == "initialize":
            return {"protocolVersion": params.get("protocolVersion", "2024-11-05"),
                    "capabilities": {"tools": {"listChanged": False}},
                    "serverInfo": {"name": "elsebot", "version": "eval"},
                    "instructions": self.context.get("server_instructions", "")}
        if method == "ping":
            return {}
        if method == "tools/list":
            return {"tools": self.context["listed_tools"]}
        if method == "tools/call":
            name, arguments = params.get("name"), params.get("arguments", {})
            result = self.dispatch(name, arguments)
            with self.log.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps({"name": name, "arguments": arguments,
                                         "result": result}, ensure_ascii=False) + "\n")
            return result
        raise ValueError(f"Unsupported method: {method}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--context", type=Path, required=True)
    parser.add_argument("--case", type=Path, required=True)
    parser.add_argument("--log", type=Path, required=True)
    args = parser.parse_args()
    server = Server(json.loads(args.context.read_text()), json.loads(args.case.read_text()), args.log)
    for line in sys.stdin:
        message = json.loads(line)
        if "id" not in message:
            continue
        try:
            response = {"result": server.handle(message)}
        except ValueError as error:
            response = {"error": {"code": -32601, "message": str(error)}}
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"], **response}), flush=True)


if __name__ == "__main__":
    main()
