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
import sys
import uuid


MISSING = object()
HOME = "/home/elsebot"
WORK = HOME + "/work"
READ_CHUNK = 12_000
TAIL_BYTES = 6_000
RESPONSE_BUDGET = 16_000
STATUS = "\x00status\x00"
# Commands `command -v` finds in the guest image (infra/guest/base.Dockerfile and else-*).
INSTALLED = {"bash", "sh", "dash", "curl", "git", "jq", "python3", "pip3", "node", "nodejs", "npm", "npx",
             "sqlite3", "rg", "fd", "fdfind", "cargo", "rustc", "gcc", "g++", "make", "unzip", "zip", "xz",
             "bzip2", "tar", "gzip", "sed", "awk", "grep", "find", "xargs", "sort", "uniq", "head", "tail",
             "wc", "cat", "ls", "chromium", "sudo", "else-mcp", "else-capabilities", "else-desktop",
             "else-browser"}
# Shell syntax the fake computer does not split: the command is then one step.
CONTROL = {"for", "while", "until", "if", "then", "else", "elif", "fi", "do", "done", "case", "esac",
           "{", "}", "function"}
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


def fit(value):
    """Production's fit: cuts the longest text field until the result fits its response budget."""
    for _ in range(16):
        text = json.dumps(value, ensure_ascii=False)
        size = len(json.dumps({"content": [{"type": "text", "text": text}]}, ensure_ascii=False).encode())
        fields = [f for f in ("stdout", "stderr", "content", "preview") if isinstance(value.get(f), str)]
        if size <= RESPONSE_BUDGET or not fields:
            break
        field = max(fields, key=lambda f: len(value[f].encode()))
        text = value[field].encode()
        keep = max(0, len(text) - (size - RESPONSE_BUDGET + 64))
        cut = text[len(text) - keep:] if field in ("stdout", "stderr") else text[:keep]
        value[field] = cut.decode(errors="ignore")
        value[f"{field}_truncated"] = True
    return value


def output(stdout="", stderr="", code=0):
    """computer_run's result, as production's output_json and fit shape it."""
    out, err = stdout.encode(), stderr.encode()
    return fit({"exit_code": code,
                "stdout": out[-TAIL_BYTES:].decode(errors="ignore"),
                "stderr": err[-TAIL_BYTES:].decode(errors="ignore"),
                "stdout_bytes": len(out), "stderr_bytes": len(err),
                "stdout_truncated": len(out) > TAIL_BYTES, "stderr_truncated": len(err) > TAIL_BYTES})


def seed(content):
    """A case's file: text, or {"bytes": N} for an opaque binary file of that size."""
    if isinstance(content, str):
        return content.encode()
    head = b"\x89PNG\r\n\x1a\n\x00"
    return (head + bytes(content["bytes"]))[:content["bytes"]]


class Unsupported(Exception):
    """Shell syntax the fake computer does not split; the whole command is then one step."""


def dollar(text, i):
    """(end, value, dynamic) of the expansion at text[i] == "$"."""
    if text.startswith("$?", i):
        return i + 2, STATUS, False
    for name in ("${HOME}", "$HOME"):
        if text.startswith(name, i) and not (text[i + len(name):i + len(name) + 1].isalnum()
                                             or text[i + len(name):i + len(name) + 1] == "_"):
            return i + len(name), HOME, False
    if text.startswith("$(", i):
        depth, j = 0, i + 1
        while j < len(text):
            depth += {"(": 1, ")": -1}.get(text[j], 0)
            if depth == 0:
                return j + 1, text[i:j + 1], True
            j += 1
        raise Unsupported
    match = re.compile(r"\$(\{[^}]*\}|\w+|[#@*!$-])").match(text, i)
    if match:
        return match.end(), match[0], True
    return i + 1, "$", False


def tokenize(text):
    """Words ("word", value, dynamic, start, end) and operators ("op", op, start, end, body).

    A word is dynamic when it holds an expansion or glob this computer cannot evaluate; $? becomes
    STATUS. A heredoc operator carries its body."""
    tokens, heredocs, i, n = [], [], 0, len(text)
    while i < n:
        c = text[i]
        if c in " \t\r":
            i += 1
        elif text.startswith("\\\n", i):
            i += 2
        elif c == "\n":
            if not (tokens and tokens[-1][0] == "op" and tokens[-1][1] in ("&&", "||", "|", ";")):
                tokens.append(("op", ";", i, i + 1, None))
            i += 1
            for index, delimiter, strip in heredocs:
                lines = []
                while True:
                    if i >= n:
                        raise Unsupported
                    end = text.find("\n", i)
                    end = n if end < 0 else end
                    line = text[i:end]
                    i = end + 1
                    if (line.lstrip("\t") if strip else line) == delimiter:
                        break
                    lines.append(line.lstrip("\t") if strip else line)
                op = tokens[index]
                tokens[index] = (*op[:4], "".join(f"{line}\n" for line in lines))
            heredocs = []
        elif c == "#" and (i == 0 or text[i - 1] in " \t\n;&|"):
            while i < n and text[i] != "\n":
                i += 1
        elif text.startswith("<<<", i) or text.startswith(">&", i) or text.startswith("&>", i) or c in "()":
            raise Unsupported
        elif text.startswith("<<", i):
            strip = text.startswith("<<-", i)
            match = re.compile(r"<<-?\s*(['\"]?)(\w+)\1").match(text, i)
            if not match:
                raise Unsupported
            heredocs.append((len(tokens), match[2], strip))
            tokens.append(("op", "<<", i, match.end(), None))
            i = match.end()
        elif text.startswith(("&&", "||", ">>"), i):
            tokens.append(("op", text[i:i + 2], i, i + 2, None))
            i += 2
        elif c in ";|<>":
            tokens.append(("op", c, i, i + 1, None))
            i += 1
        elif c == "&":
            raise Unsupported
        else:
            start, value, dynamic, quoted = i, [], False, False
            while i < n and text[i] not in " \t\r\n;&|<>()":
                c = text[i]
                if c == "'":
                    end = text.find("'", i + 1)
                    if end < 0:
                        raise Unsupported
                    value.append(text[i + 1:end])
                    i, quoted = end + 1, True
                elif c == '"':
                    i, quoted = i + 1, True
                    while i < n and text[i] != '"':
                        if text[i] == "\\" and i + 1 < n and text[i + 1] in '$`"\\\n':
                            value.append(text[i + 1] if text[i + 1] != "\n" else "")
                            i += 2
                        elif text[i] == "$":
                            i, part, more = dollar(text, i)
                            value.append(part)
                            dynamic |= more
                        elif text[i] == "`":
                            raise Unsupported
                        else:
                            value.append(text[i])
                            i += 1
                    if i >= n:
                        raise Unsupported
                    i += 1
                elif c == "\\":
                    value.append(text[i + 1:i + 2])
                    i += 2
                elif c == "$":
                    i, part, more = dollar(text, i)
                    value.append(part)
                    dynamic |= more
                elif c == "`":
                    end = text.find("`", i + 1)
                    if end < 0:
                        raise Unsupported
                    value.append(text[i:end + 1])
                    i, dynamic = end + 1, True
                elif c in "*?":
                    value.append(c)
                    i, dynamic = i + 1, True
                elif c == "~" and not value and (i + 1 == n or text[i + 1] in "/ \t\r\n;&|<>"):
                    value.append(HOME)
                    i += 1
                else:
                    value.append(c)
                    i += 1
            word = "".join(value)
            if word == "2" and not quoted and text.startswith(">", i):
                for op in ("2>&1", "2>>", "2>"):
                    if text.startswith(op, start):
                        tokens.append(("op", op, start, start + len(op), None))
                        i = start + len(op)
                        break
            else:
                tokens.append(("word", word, dynamic, start, i))
    if heredocs:
        raise Unsupported
    return tokens


def parse(command):
    """Steps (joiner, pipeline) of commands, or None when the command needs a real shell. A command
    is a dict of argv words, redirects, a heredoc body, and its source span."""
    try:
        tokens = iter(tokenize(command) + [("op", ";", len(command), len(command), None)])
    except Unsupported:
        return None
    steps, pipeline, joiner, cmd = [], [], ";", None
    for token in tokens:
        if token[0] == "word":
            cmd = cmd or {"argv": [], "out": None, "src": None, "body": None, "err": None, "start": token[3]}
            cmd["argv"].append((token[1], token[2]))
            cmd["end"] = token[4]
            continue
        op = token[1]
        if op in (">", ">>", "<", "2>", "2>>"):
            target = next(tokens)
            if target[0] != "word":
                return None
            cmd = cmd or {"argv": [], "out": None, "src": None, "body": None, "err": None, "start": token[2]}
            key = {">": "out", ">>": "out", "<": "src", "2>": "err", "2>>": "err"}[op]
            cmd[key] = (op.endswith(">>"), target[1], target[2])
            cmd["end"] = target[4]
        elif op in ("<<", "2>&1"):
            cmd = cmd or {"argv": [], "out": None, "src": None, "body": None, "err": None, "start": token[2]}
            cmd["body" if op == "<<" else "err"] = token[4] if op == "<<" else "merge"
            cmd["end"] = token[3]
        else:
            if cmd:
                if not cmd["argv"] or cmd["argv"][0][0] in CONTROL:
                    return None
                pipeline.append(cmd)
            cmd = None
            if op != "|":
                if pipeline:
                    steps.append((joiner, pipeline))
                pipeline, joiner = [], op
    return steps or None


class Computer:
    """One sample's computer: files live in memory, so what the bot writes it can read back."""

    def __init__(self, files):
        self.files = {resolve(path): seed(content) for path, content in files.items()}
        self.dirs = {WORK}
        self.executable = {path for path, data in self.files.items() if data.startswith(b"#!")}

    def is_dir(self, path):
        prefix = path.rstrip("/") + "/"
        return path in self.dirs or any(p.startswith(prefix) for p in self.files)

    def known(self, path):
        """Whether this computer knows the path's state; reads elsewhere are left to the mocks."""
        return (path in (WORK, "/dev/null") or path.startswith(WORK + "/") or path in self.files
                or path in self.dirs)

    def children(self, path):
        prefix = path.rstrip("/") + "/"
        return sorted({p[len(prefix):].split("/")[0] for p in (*self.files, *self.dirs)
                       if p.startswith(prefix) and p != prefix})

    def write(self, path, data, append=False):
        if path != "/dev/null":
            self.files[path] = (self.files.get(path, b"") if append else b"") + data

    def call(self, name, arguments):
        """Production's (result, error) for a file tool no mock answered, or None."""
        path = arguments.get("path")
        if name == "computer_write_file":
            content = arguments.get("content")
            if not isinstance(path, str) or not path or not isinstance(content, str):
                return "path and content are required.", True
            if len(content.encode()) > 65_536:
                return "content is over 64 KB.", True
            where = resolve(path)
            parent = posixpath.dirname(where)
            while parent not in ("/", HOME) and parent not in self.files:
                parent = posixpath.dirname(parent)
            if self.is_dir(where) or parent in self.files:
                reason = "Is a directory" if self.is_dir(where) else "Not a directory"
                return f"write failed: sh: 1: cannot create {path}: {reason}", True
            self.write(where, content.encode())
            return {"path": path, "bytes": len(content.encode())}, False
        if name in ("computer_read_file", "computer_fetch"):
            if not isinstance(path, str) or not path:
                return "path is required.", True
            where = resolve(path)
            data = self.files.get(where)
            if name == "computer_fetch":
                if data is None:
                    return "fetch failed: not a regular file (or not readable)", True
                return fit({"artifact_id": str(uuid.uuid5(uuid.NAMESPACE_URL, where)), "guest_path": path,
                            "size_bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                            "preview": data[:2000].decode(errors="replace")}), False
            if data is None:
                reason = "not a regular file" if self.is_dir(where) else "no such file"
                return f"read failed: {reason}: {path}", True
            offset = arguments.get("offset")
            offset = offset if isinstance(offset, int) and offset >= 0 else 0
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
            return fit({"path": path, "size_bytes": len(data), "offset": offset, "encoding": encoding,
                        "content": text, "next_offset": end if end < len(data) else None}), False
        return None

    def shell(self, command, answer):
        """computer_run's result. Modeled steps run here; each other step gets answer(text), a mock
        result or None, where text is the step's source after a `cd` to its directory. A command
        that needs a real shell is one step."""
        steps = parse(command)
        if steps is None:
            return answer(command) or output()
        cwd, out, err, code = WORK, [], [], 0
        for joiner, pipeline in steps:
            if (joiner == "&&" and code) or (joiner == "||" and not code):
                continue
            first = pipeline[0]["argv"][0][0]
            if len(pipeline) == 1 and first == "exit" and len(pipeline[0]["argv"]) <= 2:
                arg = pipeline[0]["argv"][1:]
                code = int(arg[0][0]) if arg and arg[0][0].isdigit() else code
                break
            ran = self.pipeline(pipeline, cwd, code)
            if ran is None:
                text = command[pipeline[0]["start"]:pipeline[-1]["end"]]
                result = answer(text if cwd in (WORK, None) else f"cd {cwd}/ && {text}")
                if len(steps) == 1:
                    self.capture(pipeline, result, cwd)
                    return result or output()
                result = result or output()
                code = result.get("exit_code") or 0
                stdout = "" if self.capture(pipeline, result, cwd) else str(result.get("stdout", result.get("output", "")))
                stderr = str(result.get("stderr", ""))
                if first == "cd":
                    cwd = None
            else:
                code, stdout, stderr, cwd = ran
            out.append(stdout)
            err.append(stderr)
        return output("".join(out), "".join(err), code)

    def capture(self, pipeline, result, cwd):
        """Saves a mocked step's stdout where it sends output (>, curl -o, wget -O), so the bot can
        read a fetched file back. Returns whether stdout went to a file."""
        stdout = result.get("stdout") if isinstance(result, dict) else None
        if not isinstance(stdout, str):
            return False
        targets, last = [], pipeline[-1]
        if last["out"]:
            targets.append(last["out"])
        if isinstance(last["err"], tuple) and not last["err"][2] and cwd is not None:
            stderr = result.get("stderr")
            self.write(resolve(last["err"][1], cwd), (stderr if isinstance(stderr, str) else "").encode(), last["err"][0])
        for cmd in pipeline:
            argv = [word for word, _ in cmd["argv"]]
            flags = {"curl": ("-o", "--output"), "wget": ("-O", "--output-document")}.get(argv[0], ())
            for index, arg in enumerate(argv[1:], 1):
                if arg in flags and index + 1 < len(argv):
                    targets.append((False, argv[index + 1], cmd["argv"][index + 1][1]))
                elif flags and arg.startswith(flags[1] + "="):
                    targets.append((False, arg.split("=", 1)[1], cmd["argv"][index][1]))
        saved = False
        for append, target, dynamic in targets:
            if dynamic or target in ("-", "/dev/null") or (cwd is None and not target.startswith("/")):
                continue
            self.write(resolve(target, cwd or WORK), stdout.encode(), append)
            saved = True
        return saved

    def pipeline(self, pipeline, cwd, last):
        """(exit code, stdout, stderr, cwd) of a pipeline made only of modeled commands, or None."""
        stdin, errs, code = None, [], 0
        for cmd in pipeline:
            words = [cmd["argv"]] + [[cmd[k][1:]] for k in ("out", "src", "err") if isinstance(cmd[k], tuple)]
            if any(dynamic for group in words for _, dynamic in group):
                return None
            argv = [word.replace(STATUS, str(last)) for word, _ in cmd["argv"]]
            if cwd is None and not (argv[0] == "cd" and len(argv) == 2 and argv[1].startswith("/")):
                return None
            if cmd["src"]:
                path = resolve(cmd["src"][1], cwd)
                if path not in self.files:
                    return None
                stdin = self.files[path].decode(errors="replace")
            if cmd["body"] is not None:
                stdin = cmd["body"]
            ran = self.builtin(argv[0], argv[1:], cwd or WORK, stdin)
            if ran is None:
                return None
            code, stdout, stderr, cwd = ran
            if cmd["out"]:
                self.write(resolve(cmd["out"][1], cwd), stdout.encode(), cmd["out"][0])
                stdout = ""
            if cmd["err"] == "merge":
                stdout, stderr = stdout + stderr, ""
            elif cmd["err"]:
                self.write(resolve(cmd["err"][1], cwd), stderr.encode(), cmd["err"][0])
                stderr = ""
            stdin = stdout
            errs.append(stderr)
        return code, stdin, "".join(errs), cwd

    def builtin(self, name, args, cwd, stdin):
        """(exit code, stdout, stderr, cwd) of one modeled command, or None if it is not modeled."""
        flags = [a for a in args if a.startswith("-") and a != "-"]
        paths = [a for a in args if a not in flags]
        targets = [resolve(p, cwd) for p in paths]
        if name not in ("echo", "test", "[", "command", "which") and not all(map(self.known, targets)):
            return None
        missing = "No such file or directory"
        if name == "cd":
            if len(targets) != 1:
                return None
            if not self.is_dir(targets[0]):
                return 2, "", f"sh: 1: cd: can't cd to {paths[0]}\n", cwd
            return 0, "", "", targets[0]
        if name in ("true", "false", "pwd", "whoami", "hostname") and not args:
            return int(name == "false"), {"pwd": cwd + "\n", "whoami": "elsebot\n",
                                          "hostname": "else\n"}.get(name, ""), "", cwd
        if name == "set":
            return 0, "", "", cwd
        if name == "rm" and set(flags) <= {"-f", "-r", "-rf", "-fr"}:
            gone = [p for p, t in zip(paths, targets) if t not in self.files and not self.is_dir(t)]
            if any(self.is_dir(t) for t in targets) and not any("r" in f for f in flags):
                return None
            for path in targets:
                prefix = path.rstrip("/") + "/"
                self.files = {p: d for p, d in self.files.items() if p != path and not p.startswith(prefix)}
                self.dirs = {d for d in self.dirs if d != path and not d.startswith(prefix)} or {WORK}
                self.executable.discard(path)
            if gone and not any("f" in f for f in flags):
                return 1, "", "".join(f"rm: cannot remove '{p}': No such file or directory\n" for p in gone), cwd
            return 0, "", "", cwd
        if name == "uname" and len(args) <= 1:
            text = {"-a": "Linux else 6.8.0 #1 SMP x86_64 GNU/Linux", "-m": "x86_64", "-r": "6.8.0",
                    "-s": "Linux", None: "Linux"}.get(args[0] if args else None)
            return None if text is None else (0, text + "\n", "", cwd)
        if name == "date" and set(args) <= {"-u"}:
            return 0, datetime.now(timezone.utc).strftime("%a %b %d %H:%M:%S UTC %Y") + "\n", "", cwd
        if (name == "command" and args[:1] == ["-v"]) or name == "which":
            tools = [a for a in args if not a.startswith("-")]
            found = [t for t in tools if t in INSTALLED]
            return int(len(found) < len(tools)), "".join(f"/usr/bin/{t}\n" for t in found), "", cwd
        if name == "echo":
            newline = args[:1] != ["-n"]
            words = args if newline else args[1:]
            if words[:1] and words[0].startswith("-"):
                return None
            return 0, " ".join(words) + ("\n" if newline else ""), "", cwd
        if name == "mkdir" and set(flags) <= {"-p"}:
            for path in targets:
                while path not in self.dirs and path != "/":
                    self.dirs.add(path)
                    path = posixpath.dirname(path)
            return 0, "", "", cwd
        if name == "chmod" and len(args) > 1 and not paths[0].startswith("-"):
            mode, files = args[0], targets[1:]
            if re.fullmatch(r"[0-7]{3,4}", mode):
                executable = bool(int(mode[-3]) & 1)
            elif re.fullmatch(r"[ugoa]*[+=-][rwx]+", mode):
                executable = None if "x" not in mode else "-" not in mode
            else:
                return None
            gone = [p for p, t in zip(args[1:], files) if not (t in self.files or self.is_dir(t))]
            for path in files:
                if path in self.files and executable is not None:
                    (self.executable.add if executable else self.executable.discard)(path)
            return int(bool(gone)), "", "".join(f"chmod: cannot access '{p}': {missing}\n" for p in gone), cwd
        if name in ("test", "["):
            if name == "[":
                if args[-1:] != ["]"]:
                    return None
                args = args[:-1]
            negate = args[:1] == ["!"]
            args = args[1:] if negate else args
            if len(args) != 2 or args[0] not in ("-e", "-f", "-d", "-s", "-x", "-r", "-w", "-n", "-z"):
                return None
            if args[0] in ("-n", "-z"):
                found = bool(args[1]) == (args[0] == "-n")
            else:
                path = resolve(args[1], cwd)
                if not self.known(path):
                    return None
                exists = path in self.files or self.is_dir(path)
                found = {"-e": exists, "-r": exists, "-w": exists, "-f": path in self.files,
                         "-d": self.is_dir(path), "-s": bool(self.files.get(path)),
                         "-x": path in self.executable or self.is_dir(path)}[args[0]]
            return int(found == negate), "", "", cwd
        if name in ("cat", "head", "tail", "wc"):
            count, unit, files, rest = 10, "-n", [], iter(args)
            for arg in rest:
                if name in ("head", "tail") and arg in ("-n", "-c"):
                    unit, arg = arg, "-" + next(rest, "")
                elif name in ("head", "tail") and re.fullmatch(r"-[nc]\d+", arg):
                    unit, arg = arg[:2], "-" + arg[2:]
                if name == "wc" and arg in ("-l", "-c", "-w"):
                    count = arg
                elif arg.startswith("-") and arg != "-":
                    if name not in ("head", "tail") or not arg[1:].isdigit():
                        return None
                    count = int(arg[1:])
                else:
                    files.append(arg)
            if name == "wc" and not isinstance(count, str):
                return None
            if not files and stdin is None:
                return None
            code, out, err = 0, [], []
            for arg in files or ["-"]:
                path = resolve(arg, cwd)
                if arg == "-":
                    data = (stdin or "").encode()
                elif path == "/dev/null":
                    data = b""
                elif path in self.files:
                    data = self.files[path]
                else:
                    code = 1
                    err.append(f"{name}: {arg}: {'Is a directory' if self.is_dir(path) else missing}\n")
                    continue
                text = data.decode(errors="replace")
                lines = text.splitlines(keepends=True)
                if name == "cat":
                    out.append(text)
                elif unit == "-c":
                    out.append((data[:count] if name == "head" else data[-count:] if count else b"").decode(errors="replace"))
                elif name in ("head", "tail"):
                    out.append("".join(lines[:count] if name == "head" else lines[-count:] if count else []))
                else:
                    size = {"-l": text.count("\n"), "-c": len(data), "-w": len(text.split())}[count]
                    out.append(f"{size} {arg}\n" if arg != "-" else f"{size}\n")
            return code, "".join(out), "".join(err), cwd
        if name == "ls":
            if any(set(f[1:]) - set("laAh1t") for f in flags):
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
        """computer_run. A mock that parks or errors, for the whole call or any step, answers the
        whole call; the whole call is checked first, so nothing has run then, as in production."""
        command = arguments.get("command")
        if not isinstance(command, str) or not command:
            return tool_result("command is required.", True)
        class Stop(Exception):
            pass

        def answer(text):
            mock = self.mock({"name": "computer_run", "arguments": {**arguments, "command": text}})
            if mock is None:
                return None
            result = mock["result"]
            if mock.get("error") or not isinstance(result, dict) or result.get("parked") is True:
                raise Stop(tool_result(result, mock.get("error", False)))
            return result

        try:
            answer(command)
            return tool_result(self.computer.shell(command, answer))
        except Stop as stop:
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
