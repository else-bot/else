#!/usr/bin/env python3
"""Fixture-only elsebot MCP server. No tool executes host or network actions; computer files live in memory."""

import argparse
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
    """Replaces each "{hour}", "{hour+63m}" or "{day+33h}" string with that UTC time, counted from
    the start of the current hour or day, so fixtures never go stale."""
    if isinstance(value, dict):
        return {key: stamp(item, now) for key, item in value.items()}
    if isinstance(value, list):
        return [stamp(item, now) for item in value]
    if isinstance(value, str) and (match := STAMP.fullmatch(value)):
        start = now.replace(minute=0, second=0, microsecond=0)
        if match[1] == "day":
            start = start.replace(hour=0)
        unit = {"m": "minutes", "h": "hours", "d": "days"}.get(match[3])
        offset = timedelta(**{unit: int(match[2])}) if unit else timedelta()
        return (start + offset).strftime("%Y-%m-%dT%H:%M:%SZ")
    return value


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


class Computer:
    """One sample's computer: files live in memory, so what the bot writes it can read back."""

    def __init__(self, files):
        self.files = {resolve(path): content for path, content in files.items()}
        self.dirs = {"/", "/home", HOME, WORK}
        self.executable = set()

    def is_dir(self, path):
        prefix = path.rstrip("/") + "/"
        return path in self.dirs or any(p.startswith(prefix) for p in self.files)

    def children(self, path):
        prefix = path.rstrip("/") + "/"
        return sorted({p[len(prefix):].split("/")[0] for p in (*self.files, *self.dirs)
                       if p.startswith(prefix) and p != prefix})

    def call(self, name, arguments):
        """Production's (result, error) for a computer tool no mock answered, or None."""
        path = arguments.get("path")
        if name == "computer_write_file":
            content = arguments.get("content", "")
            self.files[resolve(path)] = content
            return {"path": path, "bytes": len(content.encode())}, False
        if name in ("computer_read_file", "computer_fetch"):
            where = resolve(path)
            if where not in self.files:
                reason = "not a regular file" if self.is_dir(where) else "no such file"
                verb = "read" if name == "computer_read_file" else "fetch"
                return f"{verb} failed: {reason}: {path}", True
            data = self.files[where].encode()
            if name == "computer_fetch":
                return {"artifact_id": str(uuid.uuid5(uuid.NAMESPACE_URL, where)), "guest_path": path,
                        "size_bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                        "preview": self.files[where][:2000]}, False
            offset = arguments.get("offset", 0)
            text = data[offset:offset + READ_CHUNK].decode(errors="ignore")
            end = offset + len(text.encode())
            return {"path": path, "size_bytes": len(data), "offset": offset, "encoding": "utf-8",
                    "content": text, "next_offset": end if end < len(data) else None}, False
        if name == "computer_run":
            return output(), False
        return None

    def shell(self, command):
        """Runs a command made only of simple file reads, or returns None for the mocks to answer."""
        if not isinstance(command, str):
            return None
        # Each command's stderr redirect applies to the whole line, which is close enough for reads.
        quiet, merged = "2>/dev/null" in command, "2>&1" in command
        command = re.sub(r"\s2>(/dev/null|&1)", " ", command)
        try:
            lexer = shlex.shlex(command.replace("\n", " ; "), posix=True, punctuation_chars=True)
            lexer.whitespace_split = True
            tokens = list(lexer)
        except ValueError:
            return None
        steps, argv, joiner = [], [], ";"
        for token in tokens + [";"]:
            if token in (";", "&&", "||"):
                if argv:
                    steps.append((joiner, argv))
                argv, joiner = [], token
            elif not token.strip("();<>|&") or any(c in token for c in "$*?`"):
                return None
            else:
                argv.append(token)
        cwd, out, err, code = WORK, [], [], 0
        for joiner, argv in steps:
            if (joiner == "&&" and code) or (joiner == "||" and not code):
                continue
            ran = self.builtin(argv[0], argv[1:], cwd)
            if ran is None:
                return None
            code, stdout, stderr, cwd = ran
            out.append(stdout + stderr if merged else stdout)
            err.append("" if quiet or merged else stderr)
        return output("".join(out), "".join(err), code) if steps else None

    def builtin(self, name, args, cwd):
        """(exit code, stdout, stderr, cwd) of one read-only command, or None if it is not modeled."""
        flags = [a for a in args if a.startswith("-") and a != "-"]
        paths = [a for a in args if a not in flags]
        missing = "No such file or directory"
        if name == "cd":
            target = resolve(args[0] if args else "~", cwd)
            if not self.is_dir(target):
                return 1, "", f"cd: {args[0]}: {missing}\n", cwd
            return 0, "", "", target
        if name == "pwd":
            return 0, cwd + "\n", "", cwd
        if name == "true":
            return 0, "", "", cwd
        if name == "echo":
            newline = args[:1] != ["-n"]
            return 0, " ".join(args if newline else args[1:]) + ("\n" if newline else ""), "", cwd
        if name == "mkdir" and set(flags) <= {"-p"}:
            for path in paths:
                path = resolve(path, cwd)
                while path not in self.dirs:
                    self.dirs.add(path)
                    path = posixpath.dirname(path)
            return 0, "", "", cwd
        if name == "chmod" and len(paths) > 1 and not flags:
            gone = [p for p in paths[1:] if not (resolve(p, cwd) in self.files or self.is_dir(resolve(p, cwd)))]
            if "x" in paths[0] and "-x" not in paths[0]:
                self.executable.update(resolve(p, cwd) for p in paths[1:])
            return int(bool(gone)), "", "".join(f"chmod: cannot access '{p}': {missing}\n" for p in gone), cwd
        if name in ("test", "["):
            if name == "[":
                if args[-1:] != ["]"]:
                    return None
                args = args[:-1]
            if len(args) != 2 or args[0] not in ("-e", "-f", "-d", "-s"):
                return None
            path = resolve(args[1], cwd)
            found = {"-e": path in self.files or self.is_dir(path), "-f": path in self.files,
                     "-d": self.is_dir(path), "-s": bool(self.files.get(path))}[args[0]]
            return int(not found), "", "", cwd
        if name in ("cat", "head", "tail"):
            count, files, rest = 10, [], iter(args)
            for arg in rest:
                if name != "cat" and arg == "-n":
                    arg = "-" + next(rest, "")
                elif name != "cat" and arg.startswith("-n"):
                    arg = "-" + arg[2:]
                if arg.startswith("-"):
                    if name == "cat" or not arg[1:].isdigit():
                        return None
                    count = int(arg[1:])
                else:
                    files.append(arg)
            if not files:
                return None
            code, out, err = 0, [], []
            for arg in files:
                path = resolve(arg, cwd)
                if path in self.files:
                    lines = self.files[path].splitlines(keepends=True)
                    out.append(self.files[path] if name == "cat"
                               else "".join(lines[:count] if name == "head" else lines[-count:] if count else []))
                else:
                    code = 1
                    err.append(f"{name}: {arg}: {'Is a directory' if self.is_dir(path) else missing}\n")
            return code, "".join(out), "".join(err), cwd
        if name == "ls":
            if any(set(f[1:]) - set("laAh1") for f in flags):
                return None
            long = any("l" in f for f in flags)
            stamp_text = datetime.now(timezone.utc).strftime("%b %d %H:%M")

            def entry(path, label):
                if not long:
                    return label
                if path not in self.files:
                    return f"drwxr-xr-x 2 elsebot elsebot 4096 {stamp_text} {label}"
                mode = "-rwxr-xr-x" if path in self.executable else "-rw-r--r--"
                return f"{mode} 1 elsebot elsebot {len(self.files[path].encode())} {stamp_text} {label}"

            code, out, err = 0, [], []
            for arg in paths or ["."]:
                path = resolve(arg, cwd)
                if path in self.files:
                    out.append(entry(path, arg) + "\n")
                elif self.is_dir(path):
                    names = self.children(path)
                    header = f"{arg}:\n" if len(paths) > 1 else ""
                    out.append(header + "".join(entry(posixpath.join(path, n), n) + "\n" for n in names))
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
        if name == "computer_run" and (ran := self.computer.shell(arguments.get("command"))):
            return tool_result(ran)
        for mock in self.mocks:
            if matches(call, {k: v for k, v in mock.items() if k not in ("result", "error")}):
                result = dict(mock["result"]) if isinstance(mock["result"], dict) else mock["result"]
                # Production's with_next: a parked result without guidance gets the default.
                if (isinstance(result, dict) and result.get("parked") is True and "next" not in result
                        and name in self.context.get("parking_tools", ())):
                    result["next"] = self.context.get("parked_next", "")
                return tool_result(result, mock.get("error", False))
        if answer := self.computer.call(name, arguments):
            return tool_result(*answer)
        return tool_result({"status": "ok"})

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
