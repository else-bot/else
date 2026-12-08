//! Recognizes host shell commands that destroy data outside the bot's
//! project: disk-level changes, and recursive deletes outside it. It reads
//! through `sudo`, `ssh`, `sh -c` and similar wrappers so a remote or
//! elevated command is still seen.
//!
//! This guards against a bot running such a command without the owner's
//! approval by mistake. It is not a sandbox: a command built at run time
//! (an encoded script, a variable holding the program) passes unseen.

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

/// The first destructive simple command in `command`, run in `project`.
pub fn classify(command: &str, project: Option<&Path>) -> Option<Flagged> {
    classify_in(command, project, None)
}

/// As [`classify`], for a command a tool runs in `cwd` rather than in the
/// project: outside it, relative paths are outside it too.
pub fn classify_in(command: &str, project: Option<&Path>, cwd: Option<&Path>) -> Option<Flagged> {
    let outside = cwd.is_some_and(|cwd| {
        !cwd.is_absolute()
            || cwd.components().any(|c| c == Component::ParentDir)
            || project.is_none_or(|project| !cwd.starts_with(project))
    });
    scan(
        command,
        Context {
            project,
            remote: false,
            outside,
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
            ';' | '&' | '|' | '\n' | '(' | ')' | '`' | '{' | '}' => {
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
    fn a_relative_delete_in_a_directory_outside_the_project_is_flagged() {
        let project = Some(Path::new("/srv/bots/dev/project"));
        let within = Some(Path::new("/srv/bots/dev/project/sub"));
        assert!(classify_in("rm -rf build", project, within).is_none());
        for cwd in ["/home/me", "/srv/bots/dev/project/../other", "relative"] {
            let flagged = classify_in("rm -rf build", project, Some(Path::new(cwd)));
            assert_eq!(flagged.map(|f| f.danger), Some(Danger::Delete), "{cwd}");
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
}
