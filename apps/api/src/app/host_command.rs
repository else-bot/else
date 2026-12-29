//! Recognizes host shell commands that destroy data outside the bot's
//! project (disk-level changes and recursive deletes) or block the foreground
//! shell on pure waits and poll loops. It reads through `sudo`, `ssh`,
//! `timeout`, `sh -c`, and similar wrappers so wrapped commands are still seen.
//!
//! This guards against a bot running a destructive command without approval or
//! holding owner messages behind a blocking wait. It is not a sandbox: a
//! command built at run time (an encoded script, a variable holding the
//! program) passes unseen.

use std::path::{Component, Path};

/// What a flagged command would destroy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Danger {
    /// Formats, partitions, wipes or overwrites a disk or partition.
    Disk,
    /// Deletes a directory tree outside the project, or on another machine.
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flagged {
    pub danger: Danger,
    /// The program that does it, such as `mkfs.vfat`.
    pub program: String,
}

/// A foreground shell command whose purpose is waiting or polling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockingWait {
    /// What it waits on, such as `gh pr checks --watch`, `sleep 60`, or `poll loop`.
    pub what: String,
}

/// The first obvious pure wait or poll loop in `command`, which would block
/// owner messages if run in the foreground shell.
pub fn classify_wait(command: &str) -> Option<BlockingWait> {
    scan_wait(command, 0)
}

/// The first destructive simple command in `command`, run in `project`.
pub fn classify(command: &str, project: Option<&Path>) -> Option<Flagged> {
    scan(
        command,
        Context {
            project,
            remote: false,
            outside: false,
            depth: 0,
        },
        false,
    )
}

/// Whether `text`, such as an action an approval card describes, names a
/// disk-level change anywhere, not only where a shell would run it.
pub fn names_disk_change(text: &str) -> bool {
    scan(
        text,
        Context {
            project: None,
            remote: false,
            outside: false,
            depth: 0,
        },
        true,
    )
    .is_some_and(|flagged| flagged.danger == Danger::Disk)
}

/// Whether an approved action is exactly `command`: the whole action, or
/// its only fenced code block, with surrounding whitespace trimmed.
pub fn approves(action: &str, command: &str) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return false;
    }
    if action.trim() == command {
        return true;
    }
    match action.split("```").collect::<Vec<_>>()[..] {
        [_, block, _] => {
            block
                .split_once('\n')
                .map_or(block, |(_, body)| body)
                .trim()
                == command
        }
        _ => false,
    }
}

#[derive(Clone, Copy)]
struct Context<'a> {
    project: Option<&'a Path>,
    /// Running on another machine, where the project does not exist.
    remote: bool,
    /// An earlier `cd` left the project, so relative paths are outside it.
    outside: bool,
    depth: u8,
}

impl Context<'_> {
    fn nested(self, remote: bool) -> Self {
        Self {
            remote: self.remote || remote,
            outside: self.outside || remote,
            depth: self.depth + 1,
            ..self
        }
    }
}

const MAX_DEPTH: u8 = 8;
const FOREGROUND_SLEEP_LIMIT_SECS: f64 = 30.0;
const FOR_LOOP_SLEEP_LIMIT_SECS: f64 = 5.0;

const SUDO_WITH_ARG: &[&str] = &[
    "-u",
    "-g",
    "-h",
    "-p",
    "-C",
    "-D",
    "-r",
    "-t",
    "-U",
    "-T",
    "--user",
    "--group",
    "--host",
    "--prompt",
    "--close-from",
    "--chdir",
    "--role",
    "--type",
    "--other-user",
    "--command-timeout",
];

const SSH_WITH_ARG: &[&str] = &[
    "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o", "-p", "-Q",
    "-R", "-S", "-W", "-w", "-B",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoopFrame {
    Unbounded,
    Conditional,
    For,
    Read,
}

struct Heredoc {
    body: String,
    quoted: bool,
}

#[derive(Default)]
struct WaitSimple {
    words: Vec<String>,
    substitutions: Vec<String>,
    heredocs: Vec<Heredoc>,
    background: bool,
    piped: bool,
}

struct PendingHeredoc {
    cmd_idx: usize,
    delim: String,
    quoted: bool,
    strip_tabs: bool,
}

fn scan_wait(text: &str, depth: u8) -> Option<BlockingWait> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut loops: Vec<LoopFrame> = Vec::new();
    let commands = lex_for_wait(text);
    for (idx, simple) in commands.iter().enumerate() {
        if simple.background {
            continue;
        }
        let first = simple.words.first().map(String::as_str);
        match first {
            Some("while") => {
                let cond = simple.words.get(1).map(String::as_str);
                if matches!(cond, Some("sleep")) {
                    return Some(BlockingWait {
                        what: "poll loop".into(),
                    });
                }
                let frame = match cond {
                    Some("true" | ":") => LoopFrame::Unbounded,
                    Some("read") => LoopFrame::Read,
                    _ => LoopFrame::Conditional,
                };
                loops.push(frame);
            }
            Some("until") => {
                let cond = simple.words.get(1).map(String::as_str);
                let frame = if matches!(cond, Some("false")) {
                    LoopFrame::Unbounded
                } else {
                    LoopFrame::Conditional
                };
                loops.push(frame);
            }
            Some("for" | "select") => {
                loops.push(LoopFrame::For);
            }
            Some("done") => {
                loops.pop();
            }
            _ => {}
        }
        let in_loop = loops.last().copied();
        if let Some(found) = check_wait(&simple.words, depth, in_loop) {
            return Some(found);
        }
        for sub in &simple.substitutions {
            if let Some(found) = scan_wait(sub, depth + 1) {
                return Some(found);
            }
        }
        if !simple.heredocs.is_empty() {
            let feeds_shell = executes_stdin(&simple.words, depth)
                || (simple.piped
                    && commands
                        .get(idx + 1)
                        .is_some_and(|next| executes_stdin(&next.words, depth)));
            for heredoc in &simple.heredocs {
                if feeds_shell {
                    if let Some(found) = scan_wait(&heredoc.body, depth + 1) {
                        return Some(found);
                    }
                } else if !heredoc.quoted {
                    for sub in extract_unquoted_heredoc_subs(&heredoc.body) {
                        if let Some(found) = scan_wait(&sub, depth + 1) {
                            return Some(found);
                        }
                    }
                }
            }
        }
    }
    None
}

fn executes_stdin(words: &[String], depth: u8) -> bool {
    if depth >= MAX_DEPTH {
        return false;
    }
    let Some(words) = command_words(words) else {
        return false;
    };
    let name = program(&words[0]);
    let args = &words[1..];
    if leading_help_or_version(args) {
        return false;
    }
    match name {
        "sudo" => executes_stdin(after_options(args, SUDO_WITH_ARG), depth + 1),
        "doas" => executes_stdin(after_options(args, &["-u", "-C"]), depth + 1),
        "command" if args.first().is_some_and(|a| a == "-v" || a == "-V") => false,
        "nohup" | "time" | "command" | "exec" | "builtin" | "setsid" | "unbuffer"
        | "caffeinate" => executes_stdin(after_options(args, &[]), depth + 1),
        "nice" | "chrt" | "taskset" => {
            executes_stdin(after_options(args, &["-n", "-p"]), depth + 1)
        }
        "ionice" => executes_stdin(
            after_options(args, &["-c", "-n", "-p", "-P", "-u"]),
            depth + 1,
        ),
        "stdbuf" => executes_stdin(after_options(args, &["-i", "-o", "-e"]), depth + 1),
        "timeout" => {
            let rest = after_options(args, &["-s", "-k", "--signal", "--kill-after"]);
            if rest
                .first()
                .and_then(|d| parse_sleep_seconds(d))
                .is_some_and(|secs| secs < FOREGROUND_SLEEP_LIMIT_SECS)
            {
                return false;
            }
            executes_stdin(rest.get(1..).unwrap_or_default(), depth + 1)
        }
        "env" => {
            let mut i = 0;
            while i < args.len() {
                let arg = &args[i];
                if arg == "-S" || arg == "--split-string" {
                    return false;
                }
                if matches!(arg.as_str(), "-u" | "-C" | "--unset" | "--chdir") {
                    i += 2;
                } else if is_option(arg) || assignment(arg) {
                    i += 1;
                } else {
                    break;
                }
            }
            executes_stdin(args.get(i..).unwrap_or_default(), depth + 1)
        }
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" | "fish" => {
            if has_flag(args, &['o'], &[], &['c'], &[]) {
                return false;
            }
            if has_flag(args, &['o'], &[], &['s'], &[]) {
                return true;
            }
            let pos = positionals(args, &['o'], &[], 1);
            pos.is_empty() || pos == ["-"]
        }
        "busybox" => executes_stdin(args, depth + 1),
        "su" => !args.iter().any(|a| a == "-c" || a == "--command"),
        "ssh" => {
            let rest = after_options(args, SSH_WITH_ARG);
            let remote = rest.get(1..).unwrap_or_default();
            if remote.is_empty() {
                return true;
            }
            lex_for_wait(&remote.join(" "))
                .iter()
                .any(|cmd| executes_stdin(&cmd.words, depth + 1))
        }
        _ => false,
    }
}

fn read_heredoc_delim(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Option<(String, bool, String)> {
    let mut raw = String::new();
    while chars.peek().is_some_and(|c| matches!(c, ' ' | '\t')) {
        if let Some(c) = chars.next() {
            raw.push(c);
        }
    }
    let mut delim = String::new();
    let mut was_quoted = false;
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>') {
            break;
        }
        chars.next();
        raw.push(c);
        match c {
            '\'' => {
                was_quoted = true;
                for c in chars.by_ref() {
                    raw.push(c);
                    if c == '\'' {
                        break;
                    }
                    delim.push(c);
                }
            }
            '"' => {
                was_quoted = true;
                while let Some(c) = chars.next() {
                    raw.push(c);
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(&escaped) = chars.peek()
                                && matches!(escaped, '"' | '\\' | '$' | '`')
                            {
                                raw.push(escaped);
                                delim.push(escaped);
                                chars.next();
                            } else {
                                delim.push('\\');
                            }
                        }
                        c => delim.push(c),
                    }
                }
            }
            '\\' => {
                was_quoted = true;
                if let Some(next) = chars.next() {
                    raw.push(next);
                    if next != '\n' {
                        delim.push(next);
                    }
                }
            }
            c => delim.push(c),
        }
    }
    (!delim.is_empty()).then_some((delim, was_quoted, raw))
}

fn read_heredoc_body(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    delim: &str,
    strip_tabs: bool,
) -> (String, String) {
    let mut body = String::new();
    let mut raw = String::new();
    while chars.peek().is_some() {
        let mut line = String::new();
        let mut saw_newline = false;
        for c in chars.by_ref() {
            if c == '\n' {
                saw_newline = true;
                break;
            }
            line.push(c);
        }
        raw.push_str(&line);
        if saw_newline {
            raw.push('\n');
        }
        let trimmed = line.strip_suffix('\r').unwrap_or(&line);
        let candidate = if strip_tabs {
            trimmed.trim_start_matches('\t')
        } else {
            trimmed
        };
        if candidate == delim {
            break;
        }
        body.push_str(&line);
        if saw_newline {
            body.push('\n');
        }
    }
    (body, raw)
}

fn read_backtick_sub(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    in_double_quotes: bool,
) -> String {
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '`' => break,
            '\\' => {
                if let Some(&next) = chars.peek()
                    && (matches!(next, '$' | '`' | '\\') || (in_double_quotes && next == '"'))
                {
                    out.push(next);
                    chars.next();
                } else {
                    out.push('\\');
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn read_dollar_sub(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut out = String::new();
    let mut paren_depth: usize = 0;
    let mut pending_heredocs: Vec<(String, bool)> = Vec::new();
    let mut word_start = true;
    while let Some(c) = chars.next() {
        match c {
            ')' if paren_depth == 0 => break,
            ')' => {
                paren_depth -= 1;
                out.push(')');
                word_start = false;
            }
            '(' => {
                paren_depth += 1;
                out.push('(');
                word_start = true;
            }
            '\'' => {
                out.push('\'');
                for c in chars.by_ref() {
                    out.push(c);
                    if c == '\'' {
                        break;
                    }
                }
                word_start = false;
            }
            '"' => {
                out.push('"');
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(next) = chars.next() {
                                out.push(next);
                            }
                        }
                        '$' if chars.peek() == Some(&'(') => {
                            chars.next();
                            out.push('(');
                            let nested = read_dollar_sub(chars);
                            out.push_str(&nested);
                            out.push(')');
                        }
                        _ => {}
                    }
                }
                word_start = false;
            }
            '\\' => {
                out.push('\\');
                if let Some(next) = chars.next() {
                    out.push(next);
                }
                word_start = false;
            }
            '#' if word_start => {
                out.push('#');
                while chars.peek().is_some_and(|ch| *ch != '\n') {
                    if let Some(ch) = chars.next() {
                        out.push(ch);
                    }
                }
            }
            '<' if chars.peek() == Some(&'<') => {
                chars.next();
                out.push_str("<<");
                if chars.peek() == Some(&'<') {
                    chars.next();
                    out.push('<');
                } else {
                    let strip_tabs = chars.peek() == Some(&'-');
                    if strip_tabs {
                        chars.next();
                        out.push('-');
                    }
                    if let Some((delim, _, raw)) = read_heredoc_delim(chars) {
                        out.push_str(&raw);
                        pending_heredocs.push((delim, strip_tabs));
                    }
                }
                word_start = true;
            }
            '\n' => {
                out.push('\n');
                for (delim, strip_tabs) in std::mem::take(&mut pending_heredocs) {
                    let (_, raw) = read_heredoc_body(chars, &delim, strip_tabs);
                    out.push_str(&raw);
                }
                word_start = true;
            }
            c => {
                word_start = c.is_whitespace() || matches!(c, ';' | '|' | '&');
                out.push(c);
            }
        }
    }
    out
}

fn extract_unquoted_heredoc_subs(body: &str) -> Vec<String> {
    let mut subs = Vec::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if chars
                    .peek()
                    .is_some_and(|n| matches!(n, '$' | '`' | '\\' | '\n'))
                {
                    chars.next();
                }
            }
            '$' if chars.peek() == Some(&'(') => {
                let mut look = chars.clone();
                look.next();
                if look.peek() != Some(&'(') {
                    chars.next();
                    subs.push(read_dollar_sub(&mut chars));
                }
            }
            '`' => {
                subs.push(read_backtick_sub(&mut chars, false));
            }
            _ => {}
        }
    }
    subs
}

/// Shell lexer for wait classification: respects single quotes (never
/// scanning them for command substitutions), tracks double-quoted and
/// unquoted `$(...)` / backtick substitutions, and attaches heredoc bodies
/// to their owning commands instead of parsing them as shell lines.
fn lex_for_wait(text: &str) -> Vec<WaitSimple> {
    let mut commands: Vec<WaitSimple> = Vec::new();
    let mut subshells: Vec<usize> = Vec::new();
    let mut pending_heredocs: Vec<PendingHeredoc> = Vec::new();
    let mut simple = WaitSimple::default();
    let mut word = String::new();
    let mut quoted = false;
    let mut skip_next = false;
    let mut chars = text.chars().peekable();

    let finish_word =
        |word: &mut String, quoted: &mut bool, skip_next: &mut bool, simple: &mut WaitSimple| {
            if word.is_empty() && !*quoted {
                return;
            }
            let taken = std::mem::take(word);
            if !*skip_next {
                simple.words.push(taken);
            }
            *skip_next = false;
            *quoted = false;
        };

    let push_simple = |commands: &mut Vec<WaitSimple>,
                       simple: &mut WaitSimple,
                       pending_heredocs: &[PendingHeredoc]| {
        let has_heredoc = pending_heredocs.iter().any(|h| h.cmd_idx == commands.len());
        if !simple.words.is_empty() || !simple.substitutions.is_empty() || has_heredoc {
            commands.push(std::mem::take(simple));
        }
    };

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                quoted = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    word.push(c);
                }
            }
            '"' => {
                quoted = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(&escaped) = chars.peek()
                                && matches!(escaped, '"' | '\\' | '$' | '`' | '\n')
                            {
                                chars.next();
                                if escaped != '\n' {
                                    word.push(escaped);
                                }
                            } else {
                                word.push('\\');
                            }
                        }
                        '$' if chars.peek() == Some(&'(') => {
                            let mut look = chars.clone();
                            look.next();
                            if look.peek() == Some(&'(') {
                                word.push('$');
                            } else {
                                chars.next();
                                let sub = read_dollar_sub(&mut chars);
                                word.push_str("$(");
                                word.push_str(&sub);
                                word.push(')');
                                simple.substitutions.push(sub);
                            }
                        }
                        '`' => {
                            let sub = read_backtick_sub(&mut chars, true);
                            word.push('`');
                            word.push_str(&sub);
                            word.push('`');
                            simple.substitutions.push(sub);
                        }
                        c => word.push(c),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(c) => word.push(c),
            },
            '#' if word.is_empty() && !quoted => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            '>' => {
                if !word.is_empty() && word.chars().all(|c| c.is_ascii_digit()) {
                    word.clear();
                }
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                while chars.peek().is_some_and(|c| matches!(c, '>' | '|')) {
                    chars.next();
                }
                if chars.peek() == Some(&'&') {
                    chars.next();
                }
                skip_next = true;
            }
            '<' => {
                if !word.is_empty() && word.chars().all(|c| c.is_ascii_digit()) {
                    word.clear();
                }
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                if chars.peek() == Some(&'<') {
                    chars.next();
                    if chars.peek() == Some(&'<') {
                        chars.next();
                        skip_next = true;
                    } else {
                        let strip_tabs = chars.peek() == Some(&'-');
                        if strip_tabs {
                            chars.next();
                        }
                        if let Some((delim, was_quoted, _)) = read_heredoc_delim(&mut chars) {
                            pending_heredocs.push(PendingHeredoc {
                                cmd_idx: commands.len(),
                                delim,
                                quoted: was_quoted,
                                strip_tabs,
                            });
                        }
                        skip_next = false;
                    }
                } else {
                    if chars.peek().is_some_and(|c| matches!(c, '&' | '>')) {
                        chars.next();
                    }
                    skip_next = true;
                }
            }
            '&' => {
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                if chars.peek() == Some(&'&') {
                    chars.next();
                } else {
                    simple.background = true;
                }
                push_simple(&mut commands, &mut simple, &pending_heredocs);
                skip_next = false;
            }
            '|' => {
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                if chars.peek() == Some(&'|') {
                    chars.next();
                } else {
                    if chars.peek() == Some(&'&') {
                        chars.next();
                    }
                    simple.piped = true;
                }
                push_simple(&mut commands, &mut simple, &pending_heredocs);
                skip_next = false;
            }
            '(' => {
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                push_simple(&mut commands, &mut simple, &pending_heredocs);
                subshells.push(commands.len());
                skip_next = false;
            }
            ')' => {
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                push_simple(&mut commands, &mut simple, &pending_heredocs);
                let start = subshells.pop();
                while chars.peek().is_some_and(|ch| matches!(ch, ' ' | '\t')) {
                    chars.next();
                }
                if chars.peek() == Some(&'&') {
                    let mut look = chars.clone();
                    look.next();
                    if look.peek() != Some(&'&') {
                        chars.next();
                        if let Some(from) = start {
                            for cmd in &mut commands[from..] {
                                cmd.background = true;
                            }
                        }
                    }
                }
                skip_next = false;
            }
            '\n' => {
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                push_simple(&mut commands, &mut simple, &pending_heredocs);
                skip_next = false;
                for h in std::mem::take(&mut pending_heredocs) {
                    let (body, _) = read_heredoc_body(&mut chars, &h.delim, h.strip_tabs);
                    if let Some(cmd) = commands.get_mut(h.cmd_idx) {
                        cmd.heredocs.push(Heredoc {
                            body,
                            quoted: h.quoted,
                        });
                    }
                }
            }
            ';' | '{' | '}' => {
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
                push_simple(&mut commands, &mut simple, &pending_heredocs);
                skip_next = false;
            }
            '`' => {
                let sub = read_backtick_sub(&mut chars, false);
                word.push('`');
                word.push_str(&sub);
                word.push('`');
                simple.substitutions.push(sub);
            }
            '$' if chars.peek() == Some(&'(') => {
                let mut look = chars.clone();
                look.next();
                if look.peek() == Some(&'(') {
                    word.push('$');
                } else {
                    chars.next();
                    let sub = read_dollar_sub(&mut chars);
                    word.push_str("$(");
                    word.push_str(&sub);
                    word.push(')');
                    simple.substitutions.push(sub);
                }
            }
            c if c.is_whitespace() => {
                finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
            }
            c => word.push(c),
        }
    }
    finish_word(&mut word, &mut quoted, &mut skip_next, &mut simple);
    push_simple(&mut commands, &mut simple, &pending_heredocs);
    commands
}

fn leading_help_or_version(args: &[String]) -> bool {
    for arg in args {
        if arg == "--" || !is_option(arg) {
            break;
        }
        if arg == "-h" || arg == "--help" || arg == "--version" {
            return true;
        }
    }
    false
}

/// Checks whether `args` (before `--`) sets a flag in `short` or `long`,
/// skipping option values for options listed in `short_with_arg` / `long_with_arg`
/// and short clusters whose earlier flag takes an attached value (such as `-owide`).
fn has_flag(
    args: &[String],
    short_with_arg: &[char],
    long_with_arg: &[&str],
    short: &[char],
    long: &[&str],
) -> bool {
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            return false;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let (name, value) = match rest.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (rest, None),
            };
            if long.contains(&name) {
                let disabled = value.is_some_and(|v| {
                    v.eq_ignore_ascii_case("false") || v == "0" || v.eq_ignore_ascii_case("no")
                });
                if !disabled {
                    return true;
                }
            }
            if value.is_none() && long_with_arg.contains(&name) {
                i += 2;
                continue;
            }
        } else if let Some(cluster) = arg.strip_prefix('-')
            && !cluster.is_empty()
        {
            let mut chars = cluster.chars();
            while let Some(c) = chars.next() {
                if short.contains(&c) {
                    return true;
                }
                if short_with_arg.contains(&c) {
                    if chars.as_str().is_empty() {
                        i += 1;
                    }
                    break;
                }
            }
        }
        i += 1;
    }
    false
}

/// Extracts up to `limit` positional words from `args` before `--`, skipping
/// options and the values of `short_with_arg` / `long_with_arg`.
fn positionals<'a>(
    args: &'a [String],
    short_with_arg: &[char],
    long_with_arg: &[&str],
    limit: usize,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() && out.len() < limit {
        let arg = &args[i];
        if arg == "--" {
            break;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            if !rest.contains('=') && long_with_arg.contains(&rest) {
                i += 2;
                continue;
            }
        } else if let Some(cluster) = arg.strip_prefix('-')
            && !cluster.is_empty()
        {
            let mut chars = cluster.chars();
            let mut takes_next = false;
            while let Some(c) = chars.next() {
                if short_with_arg.contains(&c) {
                    takes_next = chars.as_str().is_empty();
                    break;
                }
            }
            i += if takes_next { 2 } else { 1 };
            continue;
        } else {
            out.push(arg.as_str());
        }
        i += 1;
    }
    out
}

fn check_wait(words: &[String], depth: u8, in_loop: Option<LoopFrame>) -> Option<BlockingWait> {
    let words = command_words(words)?;
    let name = program(&words[0]);
    let args = &words[1..];
    let inner = |words: &[String]| -> Option<BlockingWait> {
        if words.is_empty() || depth >= MAX_DEPTH {
            return None;
        }
        check_wait(words, depth + 1, in_loop)
    };
    let script = |text: &str| scan_wait(text, depth + 1);
    if leading_help_or_version(args) {
        return None;
    }
    match name {
        "sudo" => inner(after_options(args, SUDO_WITH_ARG)),
        "doas" => inner(after_options(args, &["-u", "-C"])),
        "command" if args.first().is_some_and(|a| a == "-v" || a == "-V") => None,
        "nohup" | "time" | "command" | "exec" | "builtin" | "setsid" | "unbuffer"
        | "caffeinate" => inner(after_options(args, &[])),
        "nice" | "chrt" | "taskset" => inner(after_options(args, &["-n", "-p"])),
        "ionice" => inner(after_options(args, &["-c", "-n", "-p", "-P", "-u"])),
        "stdbuf" => inner(after_options(args, &["-i", "-o", "-e"])),
        "timeout" => {
            let rest = after_options(args, &["-s", "-k", "--signal", "--kill-after"]);
            if rest
                .first()
                .and_then(|d| parse_sleep_seconds(d))
                .is_some_and(|secs| secs < FOREGROUND_SLEEP_LIMIT_SECS)
            {
                return None;
            }
            inner(rest.get(1..).unwrap_or_default())
        }
        "flock" => {
            let rest = after_options(args, &["-w", "-E", "--timeout", "--conflict-exit-code"]);
            if let Some(i) = rest.iter().position(|a| a == "-c" || a == "--command") {
                return rest.get(i + 1).and_then(|s| script(s));
            }
            inner(rest.get(1..).unwrap_or_default())
        }
        "env" => {
            let mut i = 0;
            while i < args.len() {
                let arg = &args[i];
                if arg == "-S" || arg == "--split-string" {
                    return args.get(i + 1).and_then(|s| script(s));
                }
                if matches!(arg.as_str(), "-u" | "-C" | "--unset" | "--chdir") {
                    i += 2;
                } else if is_option(arg) || assignment(arg) {
                    i += 1;
                } else {
                    break;
                }
            }
            inner(args.get(i..).unwrap_or_default())
        }
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" | "fish" | "busybox" => {
            if name == "busybox" {
                return inner(args);
            }
            let flag = args.iter().position(|arg| {
                arg == "-c" || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('c'))
            })?;
            let body = args[flag + 1..].iter().find(|arg| !is_option(arg))?;
            script(body)
        }
        "su" => {
            let i = args.iter().position(|a| a == "-c" || a == "--command")?;
            args.get(i + 1).and_then(|s| script(s))
        }
        "eval" => script(&args.join(" ")),
        "ssh" => {
            let rest = after_options(args, SSH_WITH_ARG);
            let remote = rest.get(1..).unwrap_or_default();
            if remote.is_empty() {
                return None;
            }
            script(&remote.join(" "))
        }
        "watch" => Some(BlockingWait {
            what: "watch".into(),
        }),
        "sleep" => check_sleep(args, in_loop),
        "tail"
            if has_flag(
                args,
                &['n', 'c', 's'],
                &[
                    "lines",
                    "bytes",
                    "pid",
                    "sleep-interval",
                    "max-unchanged-stats",
                ],
                &['f', 'F'],
                &["follow"],
            ) =>
        {
            Some(BlockingWait {
                what: "tail --follow".into(),
            })
        }
        "journalctl"
            if has_flag(
                args,
                &['u', 'n', 'p', 't', 'b', 'g', 'S', 'U', 'o', 'M', 'D'],
                &[
                    "unit",
                    "user-unit",
                    "lines",
                    "priority",
                    "identifier",
                    "boot",
                    "grep",
                    "since",
                    "until",
                    "output",
                    "machine",
                    "directory",
                    "file",
                ],
                &['f'],
                &["follow"],
            ) =>
        {
            Some(BlockingWait {
                what: "journalctl --follow".into(),
            })
        }
        "gh" => check_gh_wait(args),
        "kubectl" => check_kubectl_wait(args),
        "docker" => check_docker_wait(args),
        "docker-compose" => check_docker_compose_wait(args),
        "aws" => check_aws_wait(args),
        "cargo" if args.first().map(String::as_str) == Some("watch") => Some(BlockingWait {
            what: "cargo watch".into(),
        }),
        _ => check_watch_flag(name, args),
    }
}

fn parse_sleep_seconds(arg: &str) -> Option<f64> {
    let s = arg.trim();
    if s.eq_ignore_ascii_case("inf") || s.eq_ignore_ascii_case("infinity") {
        return Some(f64::INFINITY);
    }
    let (num, mult) = match s.as_bytes().last() {
        Some(b's') => (&s[..s.len() - 1], 1.0),
        Some(b'm') => (&s[..s.len() - 1], 60.0),
        Some(b'h') => (&s[..s.len() - 1], 3600.0),
        Some(b'd') => (&s[..s.len() - 1], 86400.0),
        _ => (s, 1.0),
    };
    let val: f64 = num.parse().ok()?;
    (val >= 0.0 && val.is_finite()).then_some(val * mult)
}

fn check_sleep(args: &[String], in_loop: Option<LoopFrame>) -> Option<BlockingWait> {
    let operands: Vec<&str> = args
        .iter()
        .filter(|a| !is_option(a))
        .map(String::as_str)
        .collect();
    if operands.is_empty() {
        return None;
    }
    let mut total = 0.0;
    let mut parsed_any = false;
    for arg in &operands {
        if let Some(secs) = parse_sleep_seconds(arg) {
            total += secs;
            parsed_any = true;
        }
    }
    if !parsed_any {
        return matches!(in_loop, Some(LoopFrame::Unbounded | LoopFrame::Conditional)).then(|| {
            BlockingWait {
                what: "poll loop".into(),
            }
        });
    }
    match in_loop {
        Some(LoopFrame::Unbounded | LoopFrame::Conditional) => Some(BlockingWait {
            what: "poll loop".into(),
        }),
        Some(LoopFrame::For) if total >= FOR_LOOP_SLEEP_LIMIT_SECS => Some(BlockingWait {
            what: "poll loop".into(),
        }),
        _ if total >= FOREGROUND_SLEEP_LIMIT_SECS => Some(BlockingWait {
            what: format!("sleep {}", operands.join(" ")),
        }),
        _ => None,
    }
}

fn check_gh_wait(args: &[String]) -> Option<BlockingWait> {
    const SHORT_VALS: &[char] = &['R', 'i', 'q', 't'];
    const LONG_VALS: &[&str] = &["repo", "interval", "jq", "template", "json"];
    if has_flag(args, SHORT_VALS, LONG_VALS, &['h'], &["help"]) {
        return None;
    }
    let sub = positionals(args, SHORT_VALS, LONG_VALS, 2);
    match sub.as_slice() {
        ["pr", "checks"] if has_flag(args, SHORT_VALS, LONG_VALS, &[], &["watch"]) => {
            Some(BlockingWait {
                what: "gh pr checks --watch".into(),
            })
        }
        ["run", "watch"] => Some(BlockingWait {
            what: "gh run watch".into(),
        }),
        _ => None,
    }
}

fn check_kubectl_wait(args: &[String]) -> Option<BlockingWait> {
    const SHORT_VALS: &[char] = &['n', 'l', 'o', 's', 'f', 'c', 'k', 'v'];
    const LONG_VALS: &[&str] = &[
        "namespace",
        "context",
        "kubeconfig",
        "cluster",
        "user",
        "server",
        "as",
        "as-group",
        "certificate-authority",
        "client-certificate",
        "client-key",
        "token",
        "selector",
        "field-selector",
        "output",
        "request-timeout",
        "timeout",
        "for",
        "container",
        "tail",
        "since",
        "since-time",
        "filename",
    ];
    if has_flag(args, SHORT_VALS, LONG_VALS, &['h'], &["help"]) {
        return None;
    }
    let sub = positionals(args, SHORT_VALS, LONG_VALS, 2);
    match sub.as_slice() {
        ["wait", ..] => Some(BlockingWait {
            what: "kubectl wait".into(),
        }),
        ["rollout", "status"] => Some(BlockingWait {
            what: "kubectl rollout status".into(),
        }),
        ["logs", ..]
            if has_flag(
                args,
                &['n', 'l', 'o', 's', 'c', 'k', 'v'],
                LONG_VALS,
                &['f'],
                &["follow"],
            ) =>
        {
            Some(BlockingWait {
                what: "kubectl logs --follow".into(),
            })
        }
        _ if has_flag(
            args,
            SHORT_VALS,
            LONG_VALS,
            &['w'],
            &["watch", "watch-only"],
        ) =>
        {
            Some(BlockingWait {
                what: "kubectl --watch".into(),
            })
        }
        _ => None,
    }
}

fn check_docker_compose_wait(args: &[String]) -> Option<BlockingWait> {
    const COMPOSE_SHORT_VALS: &[char] = &['f', 'p', 'n'];
    const COMPOSE_LONG_VALS: &[&str] = &[
        "file",
        "project-name",
        "profile",
        "project-directory",
        "env-file",
        "tail",
        "since",
        "until",
    ];
    let sub = positionals(args, COMPOSE_SHORT_VALS, COMPOSE_LONG_VALS, 1);
    if sub.as_slice() != ["logs"] {
        return None;
    }
    let logs_pos = args.iter().position(|a| a == "logs")?;
    let logs_args = &args[logs_pos + 1..];
    has_flag(
        logs_args,
        &['n'],
        &["tail", "since", "until"],
        &['f'],
        &["follow"],
    )
    .then(|| BlockingWait {
        what: "docker-compose logs --follow".into(),
    })
}

fn check_docker_wait(args: &[String]) -> Option<BlockingWait> {
    const GLOBAL_SHORT: &[char] = &['H', 'c', 'l'];
    const GLOBAL_LONG: &[&str] = &["host", "context", "config", "log-level"];
    if has_flag(args, GLOBAL_SHORT, GLOBAL_LONG, &['h'], &["help"]) {
        return None;
    }
    let sub = positionals(args, GLOBAL_SHORT, GLOBAL_LONG, 2);
    match sub.as_slice() {
        ["wait", ..] => Some(BlockingWait {
            what: "docker wait".into(),
        }),
        ["events", ..]
            if !has_flag(
                args,
                &['f'],
                &["filter", "format", "since"],
                &[],
                &["until"],
            ) =>
        {
            Some(BlockingWait {
                what: "docker events".into(),
            })
        }
        ["logs", ..]
            if has_flag(
                args,
                &['H', 'c', 'l', 'n'],
                &[
                    "host",
                    "context",
                    "config",
                    "log-level",
                    "tail",
                    "since",
                    "until",
                ],
                &['f'],
                &["follow"],
            ) =>
        {
            Some(BlockingWait {
                what: "docker logs --follow".into(),
            })
        }
        ["compose", ..] => {
            let compose_pos = args.iter().position(|a| a == "compose")?;
            check_docker_compose_wait(&args[compose_pos + 1..]).map(|_| BlockingWait {
                what: "docker compose logs --follow".into(),
            })
        }
        _ => None,
    }
}

fn check_aws_wait(args: &[String]) -> Option<BlockingWait> {
    const GLOBAL_LONG: &[&str] = &[
        "profile",
        "region",
        "endpoint-url",
        "output",
        "color",
        "cli-connect-timeout",
        "cli-read-timeout",
        "ca-bundle",
        "query",
    ];
    let sub = positionals(args, &[], GLOBAL_LONG, 2);
    (sub.get(1) == Some(&"wait")).then(|| BlockingWait {
        what: format!("aws {} wait", sub[0]),
    })
}

fn check_watch_flag(name: &str, args: &[String]) -> Option<BlockingWait> {
    const NON_WATCHING: &[&str] = &[
        "echo", "printf", "grep", "egrep", "fgrep", "rg", "ag", "ack", "sed", "awk", "git", "cat",
        "head", "find", "man", "help", "jq", "tr", "cut", "sort", "diff",
    ];
    const VALUE_FLAGS: &[&str] = &[
        "-m",
        "--message",
        "--body",
        "--title",
        "--notes",
        "-f",
        "--file",
        "-e",
        "--pattern",
        "-F",
        "--format",
        "-o",
        "--output",
        "--query",
    ];
    if NON_WATCHING.contains(&name) {
        return None;
    }
    let mut prev_takes_value = false;
    for arg in args {
        if arg == "--" {
            break;
        }
        if prev_takes_value {
            prev_takes_value = false;
            continue;
        }
        if VALUE_FLAGS.contains(&arg.as_str()) {
            prev_takes_value = true;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let (flag, value) = match rest.split_once('=') {
                Some((f, v)) => (f, Some(v)),
                None => (rest, None),
            };
            if matches!(flag, "watch" | "watch-only") {
                let disabled = value.is_some_and(|v| {
                    v.eq_ignore_ascii_case("false") || v == "0" || v.eq_ignore_ascii_case("no")
                });
                if !disabled {
                    return Some(BlockingWait {
                        what: format!("{name} --watch"),
                    });
                }
            }
        }
    }
    None
}

fn scan(text: &str, mut cx: Context<'_>, anywhere: bool) -> Option<Flagged> {
    if cx.depth > MAX_DEPTH {
        return None;
    }
    for simple in lex(text) {
        for target in &simple.writes {
            if device(target) {
                return Some(disk(">"));
            }
        }
        if let Some(words) = command_words(&simple.words)
            && words[0] == "cd"
        {
            cx.outside |= words.get(1).is_none_or(|target| outside(target, cx));
        }
        // A description is searched for disk changes only, so a delete it
        // names does not hide one later in the text.
        let wanted = |flagged: &Flagged| !anywhere || flagged.danger == Danger::Disk;
        let starts = if anywhere { simple.words.len() } else { 1 };
        for start in 0..starts.min(simple.words.len()) {
            if let Some(flagged) = check(&simple.words[start..], cx, anywhere).filter(wanted) {
                return Some(flagged);
            }
        }
        for word in &simple.words {
            let nested = word.contains("$(") || word.contains('`');
            // A description may quote a whole command as one word.
            let quoted_command = anywhere && word.contains(char::is_whitespace);
            if (nested || quoted_command)
                && let Some(flagged) = scan(word, cx.nested(false), anywhere)
            {
                return Some(flagged);
            }
        }
    }
    None
}

#[derive(Default)]
struct Simple {
    words: Vec<String>,
    /// Targets of output redirections.
    writes: Vec<String>,
    background: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Next {
    Word,
    Write,
    Read,
}

/// Splits shell text into simple commands, honoring quotes and escapes.
/// Command substitutions and subshells become commands of their own.
fn lex(text: &str) -> Vec<Simple> {
    let mut commands = Vec::new();
    let mut subshells = Vec::new();
    let mut simple = Simple::default();
    let mut word = String::new();
    let mut quoted = false;
    let mut next = Next::Word;
    let mut chars = text.chars().peekable();
    let finish_word =
        |word: &mut String, quoted: &mut bool, next: &mut Next, simple: &mut Simple| {
            if word.is_empty() && !*quoted {
                return;
            }
            let taken = std::mem::take(word);
            match *next {
                Next::Word => simple.words.push(taken),
                Next::Write => simple.writes.push(taken),
                Next::Read => {}
            }
            *next = Next::Word;
            *quoted = false;
        };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                quoted = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    word.push(c);
                }
            }
            '"' => {
                quoted = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(&escaped) = chars.peek()
                                && matches!(escaped, '"' | '\\' | '$' | '`')
                            {
                                word.push(escaped);
                                chars.next();
                            } else {
                                word.push('\\');
                            }
                        }
                        c => word.push(c),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(c) => word.push(c),
            },
            '#' if word.is_empty() && !quoted => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            '>' => {
                if !word.is_empty() && word.chars().all(|c| c.is_ascii_digit()) {
                    word.clear();
                }
                finish_word(&mut word, &mut quoted, &mut next, &mut simple);
                while chars.peek().is_some_and(|c| matches!(c, '>' | '|')) {
                    chars.next();
                }
                if chars.peek() == Some(&'&') {
                    chars.next();
                    next = Next::Read;
                } else {
                    next = Next::Write;
                }
            }
            '<' => {
                finish_word(&mut word, &mut quoted, &mut next, &mut simple);
                while chars.peek().is_some_and(|c| matches!(c, '<' | '-')) {
                    chars.next();
                }
                next = Next::Read;
            }
            '&' => {
                finish_word(&mut word, &mut quoted, &mut next, &mut simple);
                if chars.peek() == Some(&'&') {
                    chars.next();
                } else {
                    simple.background = true;
                }
                if !simple.words.is_empty() || !simple.writes.is_empty() {
                    commands.push(std::mem::take(&mut simple));
                }
                next = Next::Word;
            }
            '(' => {
                finish_word(&mut word, &mut quoted, &mut next, &mut simple);
                if !simple.words.is_empty() || !simple.writes.is_empty() {
                    commands.push(std::mem::take(&mut simple));
                }
                subshells.push(commands.len());
                next = Next::Word;
            }
            ')' => {
                finish_word(&mut word, &mut quoted, &mut next, &mut simple);
                if !simple.words.is_empty() || !simple.writes.is_empty() {
                    commands.push(std::mem::take(&mut simple));
                }
                let start = subshells.pop();
                while chars.peek().is_some_and(|ch| matches!(ch, ' ' | '\t')) {
                    chars.next();
                }
                if chars.peek() == Some(&'&') {
                    let mut look = chars.clone();
                    look.next();
                    if look.peek() != Some(&'&') {
                        chars.next();
                        if let Some(from) = start {
                            for cmd in &mut commands[from..] {
                                cmd.background = true;
                            }
                        }
                    }
                }
                next = Next::Word;
            }
            ';' | '|' | '\n' | '`' | '{' | '}' => {
                finish_word(&mut word, &mut quoted, &mut next, &mut simple);
                if !simple.words.is_empty() || !simple.writes.is_empty() {
                    commands.push(std::mem::take(&mut simple));
                }
                next = Next::Word;
            }
            c if c.is_whitespace() => finish_word(&mut word, &mut quoted, &mut next, &mut simple),
            '$' if chars.peek() == Some(&'(') => {
                finish_word(&mut word, &mut quoted, &mut next, &mut simple);
            }
            c => word.push(c),
        }
    }
    finish_word(&mut word, &mut quoted, &mut next, &mut simple);
    if !simple.words.is_empty() || !simple.writes.is_empty() {
        commands.push(simple);
    }
    commands
}

fn program(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn disk(program: &str) -> Flagged {
    Flagged {
        danger: Danger::Disk,
        program: program.to_owned(),
    }
}

/// A block device or partition, not a pseudo-device such as `/dev/null`.
fn device(target: &str) -> bool {
    const PSEUDO: &[&str] = &[
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/random",
        "/dev/urandom",
        "/dev/stdin",
        "/dev/stdout",
        "/dev/stderr",
        "/dev/tty",
        "/dev/console",
        "/dev/ptmx",
    ];
    const PSEUDO_DIRS: &[&str] = &[
        "/dev/fd/",
        "/dev/pts/",
        "/dev/shm/",
        "/dev/tcp/",
        "/dev/udp/",
    ];
    target.starts_with("/dev/")
        && !PSEUDO.contains(&target)
        && !PSEUDO_DIRS.iter().any(|dir| target.starts_with(dir))
}

/// A device, or a target named by a variable that may hold one, for
/// programs whose output is nearly always a disk.
fn maybe_device(target: &str) -> bool {
    device(target) || target.starts_with('$')
}

fn is_option(word: &str) -> bool {
    word.len() > 1 && word.starts_with('-')
}

/// Whether a short-option cluster such as `-af` or a long option is among `short` or `long`.
fn has_option(args: &[String], short: &[char], long: &[&str]) -> bool {
    args.iter().any(|arg| {
        if let Some(name) = arg.strip_prefix("--") {
            let name = name.split('=').next().unwrap_or(name);
            long.contains(&name)
        } else if let Some(cluster) = arg.strip_prefix('-') {
            !cluster.is_empty() && cluster.chars().any(|c| short.contains(&c))
        } else {
            false
        }
    })
}

/// Skips options of a wrapper, including the arguments of those in `with_arg`,
/// and returns the wrapped command.
fn after_options<'a>(args: &'a [String], with_arg: &[&str]) -> &'a [String] {
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            return &args[i + 1..];
        }
        if !is_option(arg) {
            break;
        }
        i += if with_arg.contains(&arg.as_str()) {
            2
        } else {
            1
        };
    }
    args.get(i..).unwrap_or_default()
}

fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// The words from the program on: leading assignments and shell keywords
/// such as `if` and `then` are skipped.
fn command_words(words: &[String]) -> Option<&[String]> {
    const KEYWORDS: &[&str] = &["if", "then", "else", "elif", "do", "while", "until", "!"];
    let start = words
        .iter()
        .position(|w| !assignment(w) && !KEYWORDS.contains(&w.as_str()))?;
    Some(&words[start..])
}

fn check(words: &[String], cx: Context<'_>, anywhere: bool) -> Option<Flagged> {
    let words = command_words(words)?;
    let name = program(&words[0]);
    let args = &words[1..];
    let inner = |words: &[String], remote: bool| -> Option<Flagged> {
        if words.is_empty() || cx.depth >= MAX_DEPTH {
            return None;
        }
        check(words, cx.nested(remote), anywhere)
    };
    let script = |text: &str, remote: bool| scan(text, cx.nested(remote), anywhere);
    match name {
        "sudo" => inner(
            after_options(
                args,
                &[
                    "-u",
                    "-g",
                    "-h",
                    "-p",
                    "-C",
                    "-D",
                    "-r",
                    "-t",
                    "-U",
                    "-T",
                    "--user",
                    "--group",
                    "--host",
                    "--prompt",
                    "--close-from",
                    "--chdir",
                    "--role",
                    "--type",
                    "--other-user",
                    "--command-timeout",
                ],
            ),
            false,
        ),
        "doas" => inner(after_options(args, &["-u", "-C"]), false),
        "command" if args.first().is_some_and(|a| a == "-v" || a == "-V") => None,
        "nohup" | "time" | "command" | "exec" | "builtin" | "setsid" | "unbuffer"
        | "caffeinate" => inner(after_options(args, &[]), false),
        "nice" | "chrt" | "taskset" => inner(after_options(args, &["-n", "-p"]), false),
        "ionice" => inner(after_options(args, &["-c", "-n", "-p", "-P", "-u"]), false),
        "stdbuf" => inner(after_options(args, &["-i", "-o", "-e"]), false),
        "timeout" => {
            let rest = after_options(args, &["-s", "-k", "--signal", "--kill-after"]);
            inner(rest.get(1..).unwrap_or_default(), false)
        }
        "flock" => {
            let rest = after_options(args, &["-w", "-E", "--timeout", "--conflict-exit-code"]);
            if let Some(i) = rest.iter().position(|a| a == "-c" || a == "--command") {
                return rest.get(i + 1).and_then(|s| script(s, false));
            }
            inner(rest.get(1..).unwrap_or_default(), false)
        }
        "xargs" => inner(
            after_options(
                args,
                &["-I", "-n", "-P", "-d", "-a", "-L", "-s", "-E", "-e", "-i"],
            ),
            false,
        ),
        "watch" => inner(after_options(args, &["-n", "-d", "--interval"]), false),
        "env" => {
            let mut i = 0;
            while i < args.len() {
                let arg = &args[i];
                if arg == "-S" || arg == "--split-string" {
                    return args.get(i + 1).and_then(|s| script(s, false));
                }
                if matches!(arg.as_str(), "-u" | "-C" | "--unset" | "--chdir") {
                    i += 2;
                } else if is_option(arg) || assignment(arg) {
                    i += 1;
                } else {
                    break;
                }
            }
            inner(args.get(i..).unwrap_or_default(), false)
        }
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" | "fish" | "busybox" => {
            if name == "busybox" {
                return inner(args, false);
            }
            let flag = args.iter().position(|arg| {
                arg == "-c" || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('c'))
            })?;
            let body = args[flag + 1..].iter().find(|arg| !is_option(arg))?;
            script(body, false)
        }
        "su" => {
            let i = args.iter().position(|a| a == "-c" || a == "--command")?;
            args.get(i + 1).and_then(|s| script(s, false))
        }
        "eval" => script(&args.join(" "), false),
        "ssh" => {
            let rest = after_options(
                args,
                &[
                    "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O",
                    "-o", "-p", "-Q", "-R", "-S", "-W", "-w", "-B",
                ],
            );
            let remote = rest.get(1..).unwrap_or_default();
            if remote.is_empty() {
                return None;
            }
            script(&remote.join(" "), true)
        }
        "rm" => remove(args, cx),
        _ => destructive(name, args),
    }
}

fn destructive(name: &str, args: &[String]) -> Option<Flagged> {
    let lower: Vec<String> = args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let any_word = |words: &[&str]| lower.iter().any(|a| words.contains(&a.as_str()));
    let flagged = match name {
        "mkfs" | "mke2fs" | "mkswap" | "mkdosfs" | "mkntfs" | "mkexfatfs" | "mformat" | "newfs"
        | "blkdiscard" | "cfdisk" | "gdisk" | "cgdisk" => true,
        n if n.starts_with("mkfs.") || n.starts_with("newfs_") => true,
        "wipefs" => {
            has_option(args, &['a', 'o'], &["all", "offset"])
                && !has_option(args, &['n'], &["no-act"])
        }
        "parted" => {
            any_word(&[
                "mklabel",
                "mktable",
                "mkpart",
                "mkpartfs",
                "rm",
                "resizepart",
                "resize",
                "rescue",
                "set",
                "toggle",
                "name",
                "disk_set",
                "disk_toggle",
                "type",
            ]) || !any_word(&[
                "print",
                "p",
                "-l",
                "--list",
                "-h",
                "--help",
                "-v",
                "--version",
            ])
        }
        "fdisk" => !has_option(args, &['l', 'h', 'V'], &["list", "help", "version"]),
        "sfdisk" => !has_option(
            args,
            &['l', 'd', 'J', 's', 'V', 'g', 'h'],
            &[
                "list",
                "dump",
                "json",
                "show-size",
                "verify",
                "show-geometry",
                "help",
                "version",
                "list-types",
            ],
        ),
        "sgdisk" => {
            const READ: &[&str] = &[
                "-p",
                "--print",
                "-i",
                "--info",
                "-v",
                "--verify",
                "-L",
                "--list-types",
                "-V",
                "--version",
                "-O",
                "--print-mbr",
                "-P",
                "--pretend",
                "-b",
                "--backup",
                "-?",
                "--help",
            ];
            args.iter()
                .filter(|a| is_option(a))
                .any(|a| !READ.contains(&a.split('=').next().unwrap_or(a)))
        }
        "dd" | "dcfldd" => args
            .iter()
            .any(|a| a.strip_prefix("of=").is_some_and(maybe_device)),
        "shred" => args.iter().any(|a| !is_option(a) && maybe_device(a)),
        "tee" | "cp" | "install" => args.iter().any(|a| !is_option(a) && device(a)),
        "ddrescue" => {
            const WITH_ARG: &[&str] = &[
                "-a", "-b", "-c", "-e", "-i", "-K", "-l", "-m", "-o", "-O", "-s", "-x", "-Z",
            ];
            let mut operands = Vec::new();
            let mut words = args.iter();
            while let Some(arg) = words.next() {
                if WITH_ARG.contains(&arg.as_str()) {
                    words.next();
                } else if !is_option(arg) {
                    operands.push(arg);
                }
            }
            operands.get(1).is_some_and(|a| maybe_device(a))
        }
        "bmaptool" => any_word(&["copy"]),
        "cryptsetup" => any_word(&[
            "luksformat",
            "erase",
            "lukserase",
            "reencrypt",
            "lukskillslot",
        ]),
        "diskutil" => any_word(&[
            "erasedisk",
            "erasevolume",
            "erasecontainer",
            "reformat",
            "partitiondisk",
            "zerodisk",
            "randomdisk",
            "secureerase",
            "splitpartition",
            "mergepartitions",
            "deletecontainer",
            "deletevolume",
            "resizevolume",
            "resizecontainer",
        ]),
        "zpool" => any_word(&["create", "destroy", "labelclear"]),
        "mdadm" => has_option(args, &['C'], &["create", "zero-superblock"]),
        _ => false,
    };
    flagged.then(|| disk(name))
}

/// Whether `target` is outside the project: absolute elsewhere, under the
/// home directory, named by a variable, climbing out with `..`, relative
/// after a `cd` out of it, or on another machine.
fn outside(target: &str, cx: Context<'_>) -> bool {
    if cx.remote || target.starts_with('~') || target.starts_with('$') || target == "-" {
        return true;
    }
    let path = Path::new(target);
    if path.components().any(|c| c == Component::ParentDir) {
        return true;
    }
    if path.is_absolute() {
        return cx.project.is_none_or(|project| !path.starts_with(project));
    }
    cx.outside
}

/// A recursive `rm` whose target is outside the project.
fn remove(args: &[String], cx: Context<'_>) -> Option<Flagged> {
    let mut options_done = false;
    let mut recursive = false;
    let mut targets = Vec::new();
    for arg in args {
        if !options_done && arg == "--" {
            options_done = true;
        } else if !options_done && is_option(arg) {
            recursive |= has_option(std::slice::from_ref(arg), &['r', 'R'], &["recursive"]);
        } else {
            targets.push(arg.as_str());
        }
    }
    (recursive && targets.iter().any(|t| outside(t, cx))).then(|| Flagged {
        danger: Danger::Delete,
        program: "rm".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn danger(command: &str) -> Option<Danger> {
        classify(command, Some(Path::new("/home/me/bots/dev/project"))).map(|f| f.danger)
    }

    #[test]
    fn disk_changes_are_flagged_through_wrappers() {
        for command in [
            "sudo mkfs.vfat -F 32 -n MSI_BIOS /dev/sdb1",
            "ssh pc 'sudo mkfs.vfat -F 32 -n MSI_BIOS /dev/sdb1'",
            "ssh -i ~/.ssh/id pc sudo parted -s /dev/sdb mklabel msdos",
            "ssh pc \"sudo sh -c 'wipefs -a /dev/sdb'\"",
            "bash -lc \"dd if=bios.img of=/dev/sdb bs=4M status=progress\"",
            "lsblk && sudo sgdisk --zap-all /dev/nvme1n1",
            "diskutil eraseDisk FAT32 MSI_BIOS MBRFormat /dev/disk4",
            "printf 'o\\nn\\np\\n\\n\\n\\nw\\n' | sudo fdisk /dev/sdb",
            "cat bios.img > /dev/sdb",
            "sudo tee /dev/sdb < bios.img",
            "DEV=/dev/sdb; sudo env LC_ALL=C mkfs.ext4 \"$DEV\"",
            "echo \"$(sudo mkfs.ext4 /dev/sdc)\"",
            "ssh pc <<'EOF'\nsudo mkfs.exfat /dev/sdb1\nEOF",
            "timeout 60 sudo -u root /sbin/mkfs.vfat /dev/sdb1",
            "echo /dev/sdb1 | xargs -I{} sudo mkfs.vfat {}",
            "ssh pc sudo --user root mkfs.vfat /dev/sdb1",
            "if sudo mkfs.vfat /dev/sdb1; then echo ok; fi",
            "printf 'mklabel msdos\\nquit\\n' | sudo parted /dev/sdb",
            "sudo cp bios.img /dev/sdb",
            "sudo ddrescue bios.img /dev/sdb",
            "sudo ddrescue -f -b 512 bios.img /dev/sdb map.log",
        ] {
            assert_eq!(danger(command), Some(Danger::Disk), "{command}");
        }
    }

    #[test]
    fn reads_and_mentions_are_not_flagged() {
        for command in [
            "lsblk -f",
            "sudo fdisk -l /dev/sdb",
            "sudo parted /dev/sdb print",
            "sudo wipefs /dev/sdb",
            "sudo sgdisk -p /dev/sdb",
            "dd if=/dev/sdb of=backup.img bs=4M",
            "dd if=/dev/zero of=test.bin count=1",
            "grep -r mkfs docs/",
            "echo 'run mkfs.vfat later'",
            "man wipefs",
            "make build 2>/dev/null > /dev/null",
            "cargo test 2>&1 | tail",
            "diskutil list",
            "ssh pc lsblk",
            "rm -rf target node_modules ./build",
            "rm -rf /home/me/bots/dev/project/dist",
            "rm /tmp/file.txt",
            "command -v mkfs.vfat",
            "log=build.log; make > \"$log\"",
            "cd src && rm -rf generated",
        ] {
            assert_eq!(danger(command), None, "{command}");
        }
    }

    #[test]
    fn recursive_deletes_outside_the_project_are_flagged() {
        for command in [
            "rm -rf ~/Downloads",
            "rm -r -f /var/lib/docker",
            "sudo rm --recursive --force /",
            "rm -rf ../other-bot",
            "rm -Rf \"$HOME\"/notes",
            "ssh pc 'rm -rf build'",
            "find . -name x; rm -rf -- /etc",
            "cd /tmp && rm -rf old-build",
            "cd && rm -rf .cache",
        ] {
            assert_eq!(danger(command), Some(Danger::Delete), "{command}");
        }
    }

    #[test]
    fn an_action_description_names_a_disk_change_anywhere() {
        assert!(names_disk_change(
            "Format the USB stick on pc:\n```\nssh pc sudo mkfs.vfat -F 32 /dev/sdb1\n```"
        ));
        assert!(names_disk_change("Format it with mkfs.vfat /dev/sdb1"));
        assert!(names_disk_change(
            "Format the stick by running \"ssh pc sudo mkfs.vfat /dev/sdb1\""
        ));
        assert!(!names_disk_change(
            "Delete ~/Downloads/old with rm -rf ~/Downloads/old"
        ));
        assert!(!names_disk_change("Copy the BIOS file to the stick"));
    }

    #[test]
    fn an_approval_covers_only_its_exact_command() {
        let action = "Format the stick:\n```sh\nssh pc 'sudo mkfs.vfat -n \"A  B\" /dev/sdb1'\n```";
        assert!(approves(
            action,
            "ssh pc 'sudo mkfs.vfat -n \"A  B\" /dev/sdb1'\n"
        ));
        assert!(!approves(
            action,
            "ssh pc 'sudo mkfs.vfat -n \"A B\" /dev/sdb1'"
        ));
        assert!(!approves(action, "sudo mkfs.vfat /dev/sdb1"));
        let guarded = "```\ntest -b /dev/sdb1 && sudo mkfs.vfat /dev/sdb1\n```";
        assert!(!approves(guarded, "sudo mkfs.vfat /dev/sdb1"));
        let either = "```\nmkfs.vfat /dev/sdb1\n```\nor\n```\nmkfs.vfat /dev/sdc1\n```";
        assert!(!approves(either, "mkfs.vfat /dev/sdb1"));
        assert!(!approves("```\nmkfs.vfat /dev/sdb1", "mkfs.vfat /dev/sdb1"));
        assert!(approves("rm -rf ~/old", " rm -rf ~/old "));
        assert!(!approves("rm -rf ~/old", ""));
    }

    #[test]
    fn obvious_pure_waits_and_poll_loops_are_flagged() {
        for (command, expected) in [
            (
                "timeout 420 gh pr checks 919 --watch",
                "gh pr checks --watch",
            ),
            (
                "gh -R else-bot/else pr checks 919 --watch",
                "gh pr checks --watch",
            ),
            (
                "cd /repo && timeout 300 gh pr checks 42 --watch",
                "gh pr checks --watch",
            ),
            ("gh run watch 12345 --exit-status", "gh run watch"),
            ("ssh box 'gh run watch 99'", "gh run watch"),
            ("out=\"$(gh run watch 5)\"", "gh run watch"),
            ("sleep 30", "sleep 30"),
            ("sleep 60", "sleep 60"),
            ("sleep 2m", "sleep 2m"),
            ("sleep 1h", "sleep 1h"),
            ("sleep infinity", "sleep infinity"),
            ("sleep 20 20", "sleep 20 20"),
            ("bash -c 'sleep 120'", "sleep 120"),
            (
                "while true; do gh pr checks 919; sleep 10; done",
                "poll loop",
            ),
            (
                "while :; do curl -sf http://example.com && break; sleep 2; done",
                "poll loop",
            ),
            (
                "until gh pr view 919 | grep MERGED; do sleep 15; done",
                "poll loop",
            ),
            ("until test -f ready; do sleep 0.5; done", "poll loop"),
            ("while ! gh pr checks 919; do sleep 3; done", "poll loop"),
            ("while sleep 5; do ls; done", "poll loop"),
            ("for i in $(seq 60); do sleep 10; done", "poll loop"),
            ("watch -n 5 ls", "watch"),
            ("watch -n 5 df -h", "watch"),
            ("watch du -sh .", "watch"),
            ("tail -f /var/log/app.log", "tail --follow"),
            ("tail -F app.log", "tail --follow"),
            ("journalctl -f -u else-api", "journalctl --follow"),
            ("docker logs -f web", "docker logs --follow"),
            (
                "docker compose logs --follow web",
                "docker compose logs --follow",
            ),
            ("docker-compose logs -f", "docker-compose logs --follow"),
            ("docker wait web", "docker wait"),
            ("docker events", "docker events"),
            ("kubectl wait --for=condition=ready pod/web", "kubectl wait"),
            (
                "kubectl -n prod rollout status deployment/web",
                "kubectl rollout status",
            ),
            ("kubectl -n prod logs -f pod/web", "kubectl logs --follow"),
            ("kubectl get pods -w", "kubectl --watch"),
            (
                "aws --region us-east-1 ecs wait services-stable --cluster prod",
                "aws ecs wait",
            ),
            ("cargo watch -x test", "cargo watch"),
            ("npx vitest --watch", "npx --watch"),
            ("sleep 60 && (echo hi) &", "sleep 60"),
            ("ssh box <<'EOF'\ngh run watch 5\nEOF", "gh run watch"),
            ("ssh box <<'EOF'\nsleep 60\nEOF", "sleep 60"),
            ("ssh box 'bash -s' <<'EOF'\nsleep 60\nEOF", "sleep 60"),
            (
                "bash <<'EOF'\nwhile true; do sleep 5; done\nEOF",
                "poll loop",
            ),
            (
                "sudo sh <<-EOF\n\twhile true; do sleep 5; done\nEOF",
                "poll loop",
            ),
            ("cat <<'EOF' | sh\nsleep 60\nEOF", "sleep 60"),
            ("cat <<EOF\n$(sleep 60)\nEOF", "sleep 60"),
            ("echo \"`gh run watch 5`\"", "gh run watch"),
        ] {
            let found = classify_wait(command);
            assert_eq!(
                found.as_ref().map(|w| w.what.as_str()),
                Some(expected),
                "{command}"
            );
        }
    }

    #[test]
    fn normal_commands_mutations_and_short_sleeps_are_not_flagged_as_waits() {
        for command in [
            "cargo build --release",
            "cargo test --workspace",
            "git push origin main",
            "git merge origin/main",
            "gh pr checks 919",
            "gh pr checks 919 -w",
            "gh pr view 919",
            "gh run view 12345",
            "gh pr checks --help",
            "watch --help",
            "sleep 1",
            "sleep 5",
            "sleep 29",
            "sleep 0.5",
            "timeout 5 tail -f app.log",
            "(sleep 30; kill $pid) &",
            "tail -n 50 app.log",
            "journalctl -n 100 -u else-api",
            "journalctl -ufoo",
            "docker logs --tail 50 web",
            "docker events --until 2026-12-30T00:00:00Z",
            "kubectl get pods",
            "kubectl get pods -owide",
            "kubectl logs -lapp=foo pod/web",
            "kubectl rollout history deployment/web",
            "echo 'gh pr checks --watch'",
            "grep -- '--watch' src/main.rs",
            "rg 'sleep 60' tests/",
            "git commit -m 'avoid --watch in shell'",
            "gh issue create --body --watch",
            "vitest --watch=false",
            "for i in 1 2 3; do curl -sf localhost:8080/health && break; sleep 1; done",
            "while read url; do curl \"$url\"; sleep 5; done < urls.txt",
            "helm upgrade --install app ./chart --wait",
            "aws ecs describe-services --cluster prod",
            "git commit -m \"$(cat <<'EOF'\nfix: stop polling\n\nwatch the queue instead of sleeping\nEOF\n)\"",
            "git commit -m \"$(cat <<'EOF'\nfix(parser): handle ) in body\n\nwatch the queue instead of sleeping\nEOF\n)\"",
            "gh pr create --title x --body 'Bots ran `gh pr checks 1 --watch` in the shell'",
            "gh pr create --title x --body 'Bots ran $(sleep 60) in the shell'",
            "gh pr create --body \"$(cat <<'EOF'\nReplaces `sleep 60` with a job.\nEOF\n)\"",
            "cat > poll.sh <<'EOF'\nwhile true; do\n  curl -s x\n  sleep 60\ndone\nEOF",
            "cat > poll.sh <<EOF\nwhile true; do\n  curl -s x\n  sleep 60\ndone\nEOF",
            "ssh box 'cat > poll.sh' <<'EOF'\nwhile true; do\n  curl -s x\n  sleep 60\ndone\nEOF",
            "echo \"\\$(sleep 60)\"",
            "echo \"\\`sleep 60\\`\"",
        ] {
            assert_eq!(classify_wait(command), None, "{command}");
        }
    }
}
