//! Runs code blocks with an interpreter or compiler found on this machine and collects what they
//! print.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rune::Waker;

const MAX_LINES: usize = 2000;
const MAX_BYTES: usize = 256 * 1024;
const MAX_LINE_CHARS: usize = 4000;
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Js,
    Ts,
    Sh,
    Bash,
    Zsh,
    Python,
    Ruby,
    Php,
    Perl,
    Lua,
    Go,
    Rust,
    Swift,
    C,
    Cpp,
    Java,
}

/// A program that can run a language. In `args`, `{file}` is the script and `{out}` the binary a
/// compiler builds, which then runs.
struct Engine {
    bin: &'static str,
    args: &'static [&'static str],
}

macro_rules! e {
    ($bin:literal, [$($arg:expr),* $(,)?]) => {
        Engine { bin: $bin, args: &[$($arg),*] }
    };
}

const FILE: &str = "{file}";
const OUT: &str = "{out}";

impl Engine {
    fn compiles(&self) -> bool {
        self.args.contains(&OUT)
    }
}

impl Lang {
    /// The language a fenced block's info string names, when it is one that can run.
    pub fn from_tag(tag: &str) -> Option<Lang> {
        Some(match tag.to_ascii_lowercase().as_str() {
            "js" | "javascript" | "mjs" | "node" => Lang::Js,
            "ts" | "typescript" | "mts" => Lang::Ts,
            "sh" | "shell" => Lang::Sh,
            "bash" => Lang::Bash,
            "zsh" => Lang::Zsh,
            "python" | "py" | "python3" => Lang::Python,
            "ruby" | "rb" => Lang::Ruby,
            "php" => Lang::Php,
            "perl" | "pl" => Lang::Perl,
            "lua" => Lang::Lua,
            "go" | "golang" => Lang::Go,
            "rust" | "rs" => Lang::Rust,
            "swift" => Lang::Swift,
            "c" => Lang::C,
            "cpp" | "c++" | "cxx" => Lang::Cpp,
            "java" => Lang::Java,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Js => "JavaScript",
            Lang::Ts => "TypeScript",
            Lang::Sh => "shell",
            Lang::Bash => "Bash",
            Lang::Zsh => "Zsh",
            Lang::Python => "Python",
            Lang::Ruby => "Ruby",
            Lang::Php => "PHP",
            Lang::Perl => "Perl",
            Lang::Lua => "Lua",
            Lang::Go => "Go",
            Lang::Rust => "Rust",
            Lang::Swift => "Swift",
            Lang::C => "C",
            Lang::Cpp => "C++",
            Lang::Java => "Java",
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Lang::Js => "main.mjs",
            Lang::Ts => "main.ts",
            Lang::Sh => "main.sh",
            Lang::Bash => "main.bash",
            Lang::Zsh => "main.zsh",
            Lang::Python => "main.py",
            Lang::Ruby => "main.rb",
            Lang::Php => "main.php",
            Lang::Perl => "main.pl",
            Lang::Lua => "main.lua",
            Lang::Go => "main.go",
            Lang::Rust => "main.rs",
            Lang::Swift => "main.swift",
            Lang::C => "main.c",
            Lang::Cpp => "main.cpp",
            Lang::Java => "Main.java",
        }
    }

    /// What can run it, most preferred first. Bun runs TypeScript natively, so it leads for
    /// `ts`; plain JavaScript prefers Node.
    fn engines(self) -> &'static [Engine] {
        const BUN: Engine = e!("bun", ["run", FILE]);
        const DENO: Engine = e!("deno", ["run", "--allow-all", "--quiet", FILE]);
        match self {
            Lang::Js => &[e!("node", [FILE]), BUN, DENO],
            // Unflagged since Node 22.18; the flag keeps 22.6–22.17 working.
            Lang::Ts => &[BUN, e!("node", ["--experimental-strip-types", "--no-warnings", FILE]), DENO],
            Lang::Sh => &[e!("sh", [FILE])],
            Lang::Bash => &[e!("bash", [FILE])],
            Lang::Zsh => &[e!("zsh", [FILE])],
            Lang::Python => &[e!("python3", ["-u", FILE]), e!("python", ["-u", FILE])],
            Lang::Ruby => &[e!("ruby", [FILE])],
            Lang::Php => &[e!("php", [FILE])],
            Lang::Perl => &[e!("perl", [FILE])],
            Lang::Lua => &[e!("lua", [FILE]), e!("luajit", [FILE])],
            Lang::Go => &[e!("go", ["run", FILE])],
            Lang::Rust => &[e!("rustc", ["--edition", "2021", "-o", OUT, FILE])],
            Lang::Swift => &[e!("swift", [FILE])],
            Lang::C => &[e!("cc", [FILE, "-o", OUT]), e!("clang", [FILE, "-o", OUT]), e!("gcc", [FILE, "-o", OUT])],
            Lang::Cpp => &[
                e!("c++", ["-std=c++20", FILE, "-o", OUT]),
                e!("clang++", ["-std=c++20", FILE, "-o", OUT]),
                e!("g++", ["-std=c++20", FILE, "-o", OUT]),
            ],
            Lang::Java => &[e!("java", [FILE])],
        }
    }

    /// The source file for `code`: a Rust snippet without `fn main` runs as its body, and a Go
    /// snippet without a package clause gets `package main`.
    fn source(self, code: &str) -> String {
        let has_line = |prefix: &str| code.lines().any(|l| l.trim_start().starts_with(prefix));
        match self {
            Lang::Rust if !code.contains("fn main") => format!("fn main() {{\n{code}\n}}\n"),
            Lang::Go if !has_line("package ") => format!("package main\n\n{code}"),
            _ => code.to_owned(),
        }
    }
}

/// An app opened from Finder gets launchd's bare PATH, without Homebrew, version managers or
/// per-user install folders, so look in the usual places too, before the system's own copies.
fn search_dirs() -> Vec<PathBuf> {
    const SYSTEM: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
    let path: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let mut dirs: Vec<PathBuf> = path.into_iter().filter(|d| !SYSTEM.iter().any(|s| d == Path::new(s))).collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for sub in [
            ".bun/bin",
            ".deno/bin",
            ".volta/bin",
            ".cargo/bin",
            ".local/bin",
            ".pyenv/shims",
            ".rbenv/shims",
            ".local/share/mise/shims",
            ".asdf/shims",
            ".local/share/fnm/aliases/default/bin",
            "go/bin",
        ] {
            dirs.push(home.join(sub));
        }
        dirs.extend(newest_nvm_node(&home.join(".nvm/versions/node")));
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/go/bin"].into_iter().chain(SYSTEM) {
        dirs.push(PathBuf::from(d));
    }
    dirs
}

fn newest_nvm_node(root: &Path) -> Option<PathBuf> {
    let version = |name: &str| -> Vec<u64> { name.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .max_by_key(|n| version(n))
        .map(|n| root.join(n).join("bin"))
}

/// Looked up on every run, so a runtime installed while the app is open is picked up.
fn engine_for(lang: Lang) -> Option<(&'static Engine, PathBuf)> {
    let dirs = search_dirs();
    lang.engines().iter().find_map(|e| dirs.iter().map(|d| d.join(e.bin)).find(|p| p.is_file()).map(|p| (e, p)))
}

fn missing(lang: Lang) -> String {
    let bins: Vec<&str> = lang.engines().iter().map(|e| e.bin).collect();
    let list = match bins.as_slice() {
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
        [] => String::new(),
    };
    let hint = match lang {
        Lang::Ts => " (Node needs 22.6 or later)",
        Lang::C | Lang::Cpp | Lang::Swift => " (on a Mac: xcode-select --install)",
        _ => "",
    };
    format!("Couldn't find {list}. Install it to run {} blocks{hint}.", lang.name())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Exited(i32),
    /// Ended by a signal (including Stop).
    Killed,
    /// Never started: no runtime, or it could not be launched.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub stderr: bool,
    pub text: String,
}

#[derive(Debug)]
pub struct Output {
    pub lines: Vec<Line>,
    pub status: Status,
    /// What ran it, e.g. "bun" or "python3".
    pub engine: &'static str,
    pub elapsed: Duration,
    /// Output past [`MAX_LINES`] / [`MAX_BYTES`] was dropped.
    pub truncated: bool,
    bytes: usize,
    started: Instant,
}

impl Output {
    fn push(&mut self, stderr: bool, raw: &[u8]) {
        if self.lines.len() >= MAX_LINES || self.bytes >= MAX_BYTES {
            self.truncated = true;
            return;
        }
        let text = clean(&String::from_utf8_lossy(raw));
        self.bytes += text.len();
        self.lines.push(Line { stderr, text });
    }
}

/// One run of a code block. Dropping it stops the process.
pub struct Run {
    out: Arc<Mutex<Output>>,
    child: Arc<Mutex<Option<Child>>>,
    version: Arc<AtomicU64>,
    seen: AtomicU64,
}

impl Run {
    pub fn start(lang: Lang, code: &str, waker: Option<Waker>) -> Run {
        let version = Arc::new(AtomicU64::new(1));
        let bump = {
            let version = version.clone();
            move || {
                version.fetch_add(1, Ordering::Relaxed);
                if let Some(w) = &waker {
                    w();
                }
            }
        };
        let fail = |engine: &'static str, msg: String| Run::finished(engine, Vec::new(), Status::Failed(msg));
        let Some((engine, bin)) = engine_for(lang) else {
            return fail("", missing(lang));
        };
        let dir = match scratch_dir() {
            Ok(d) => d,
            Err(e) => return fail(engine.bin, format!("Cannot create a temporary folder: {e}")),
        };
        let file = dir.join(lang.file_name());
        if let Err(e) = std::fs::write(&file, lang.source(code)) {
            let _ = std::fs::remove_dir_all(&dir);
            return fail(engine.bin, format!("Cannot write the script: {e}"));
        }
        let out_bin = dir.join("main");
        let args = engine.args.iter().map(|&a| match a {
            FILE => file.clone().into_os_string(),
            OUT => out_bin.clone().into_os_string(),
            a => a.into(),
        });
        let mut cmd = if engine.compiles() {
            // Build, then replace the shell with the program so Stop reaches it.
            let mut c = Command::new("/bin/sh");
            c.arg("-c").arg(r#""$@" && exec "$MN_OUT""#).arg("sh").arg(&bin).args(args).env("MN_OUT", &out_bin);
            c
        } else {
            let mut c = Command::new(&bin);
            c.args(args);
            c
        };
        cmd.current_dir(std::env::var_os("HOME").map_or_else(|| dir.clone(), PathBuf::from))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("NO_COLOR", "1")
            .env("FORCE_COLOR", "0")
            .env("PYTHONUNBUFFERED", "1");
        if let Some(bin_dir) = bin.parent() {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let joined = std::env::join_paths(std::iter::once(bin_dir.to_path_buf()).chain(std::env::split_paths(&path)));
            if let Ok(p) = joined {
                cmd.env("PATH", p);
            }
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return fail(engine.bin, format!("Cannot start {}: {e}", bin.display()));
            }
        };
        let out = Arc::new(Mutex::new(Output {
            lines: Vec::new(),
            status: Status::Running,
            engine: engine.bin,
            elapsed: Duration::ZERO,
            truncated: false,
            bytes: 0,
            started: Instant::now(),
        }));
        let readers: Vec<_> = [child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>), child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>)]
            .into_iter()
            .enumerate()
            .filter_map(|(i, r)| r.map(|r| (i == 1, r)))
            .map(|(stderr, r)| {
                let out = out.clone();
                let bump = bump.clone();
                std::thread::spawn(move || pump(r, stderr, &out, &bump))
            })
            .collect();
        let child = Arc::new(Mutex::new(Some(child)));
        {
            let out = out.clone();
            let child = child.clone();
            let dir = dir.clone();
            std::thread::spawn(move || {
                let status = loop {
                    let polled = match lock(&child).as_mut() {
                        Some(c) => c.try_wait(),
                        None => break None,
                    };
                    match polled {
                        Ok(Some(s)) => break Some(s),
                        Ok(None) => std::thread::sleep(POLL),
                        Err(_) => break None,
                    }
                };
                // Let the readers drain what the process printed last, unless something it
                // started keeps the pipes open.
                let deadline = Instant::now() + Duration::from_millis(300);
                for r in readers {
                    while !r.is_finished() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                {
                    let mut o = lock(&out);
                    o.elapsed = o.started.elapsed();
                    o.status = match status.and_then(|s| s.code()) {
                        Some(code) => Status::Exited(code),
                        None => Status::Killed,
                    };
                }
                lock(&child).take();
                let _ = std::fs::remove_dir_all(&dir);
                bump();
            });
        }
        Run { out, child, version, seen: AtomicU64::new(0) }
    }

    /// A run that already ended, for failures and headless scenes.
    pub fn finished(engine: &'static str, lines: Vec<Line>, status: Status) -> Run {
        let bytes = lines.iter().map(|l| l.text.len()).sum();
        Run {
            out: Arc::new(Mutex::new(Output {
                lines,
                status,
                engine,
                elapsed: Duration::from_millis(42),
                truncated: false,
                bytes,
                started: Instant::now(),
            })),
            child: Arc::new(Mutex::new(None)),
            version: Arc::new(AtomicU64::new(1)),
            seen: AtomicU64::new(0),
        }
    }

    pub fn output(&self) -> MutexGuard<'_, Output> {
        lock(&self.out)
    }

    pub fn running(&self) -> bool {
        self.output().status == Status::Running
    }

    pub fn stop(&self) {
        if let Some(c) = lock(&self.child).as_mut() {
            let _ = c.kill();
        }
    }

    /// Whether output or status changed since the last call.
    pub fn take_changed(&self) -> bool {
        let v = self.version.load(Ordering::Relaxed);
        self.seen.swap(v, Ordering::Relaxed) != v
    }

    /// Everything printed, as plain text.
    pub fn text(&self) -> String {
        let o = self.output();
        let mut s = String::with_capacity(o.bytes + o.lines.len());
        for l in &o.lines {
            s.push_str(&l.text);
            s.push('\n');
        }
        s
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn pump(r: Box<dyn Read + Send>, stderr: bool, out: &Mutex<Output>, bump: &(impl Fn() + ?Sized)) {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                }
                lock(out).push(stderr, &buf);
                bump();
            }
        }
    }
}

/// A fresh folder only this user can read, never one that already exists: on a shared `/tmp`,
/// another user could otherwise create the folder first and swap the script before it runs.
fn scratch_dir() -> std::io::Result<PathBuf> {
    static N: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("markdown-note-run-{}-{n}", std::process::id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Drops ANSI escape sequences, keeps what a terminal would show after a carriage return, expands
/// tabs and caps very long lines.
fn clean(s: &str) -> String {
    let s = s.strip_suffix('\r').unwrap_or(s);
    let s = s.rsplit('\r').next().unwrap_or(s);
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut count = 0;
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            },
            '\t' => {
                let pad = 4 - count % 4;
                out.extend(std::iter::repeat_n(' ', pad));
                count += pad;
            }
            c if c.is_control() => {}
            c => {
                out.push(c);
                count += 1;
            }
        }
        if count >= MAX_LINE_CHARS {
            out.push('…');
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(run: &Run) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while run.running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn tags_map_to_languages() {
        assert_eq!(Lang::from_tag("JS"), Some(Lang::Js));
        assert_eq!(Lang::from_tag("typescript"), Some(Lang::Ts));
        assert_eq!(Lang::from_tag("py"), Some(Lang::Python));
        assert_eq!(Lang::from_tag("c++"), Some(Lang::Cpp));
        assert_eq!(Lang::from_tag("rs"), Some(Lang::Rust));
        assert_eq!(Lang::from_tag("json"), None);
        assert_eq!(Lang::from_tag("console"), None);
        assert_eq!(Lang::from_tag(""), None);
    }

    #[test]
    fn snippets_get_the_boilerplate_they_need() {
        assert_eq!(Lang::Rust.source("println!(\"x\");"), "fn main() {\nprintln!(\"x\");\n}\n");
        assert_eq!(Lang::Rust.source("fn main() {}"), "fn main() {}");
        assert_eq!(Lang::Go.source("func main() {}"), "package main\n\nfunc main() {}");
        assert_eq!(Lang::Go.source("package main\nfunc main() {}"), "package main\nfunc main() {}");
    }

    #[test]
    fn missing_runtime_names_what_to_install() {
        assert_eq!(missing(Lang::Python), "Couldn't find python3 or python. Install it to run Python blocks.");
        assert_eq!(missing(Lang::Js), "Couldn't find node, bun or deno. Install it to run JavaScript blocks.");
    }

    #[test]
    fn every_language_runs_when_its_tools_are_installed() {
        let cases: &[(Lang, &str)] = &[
            (Lang::Sh, "echo \"hi $((40 + 2))\""),
            (Lang::Bash, "x=(40 2)\necho \"hi $((x[0] + x[1]))\""),
            (Lang::Zsh, "print \"hi $((40 + 2))\""),
            (Lang::Python, "print(\"hi\", 40 + 2)"),
            (Lang::Ruby, "puts \"hi #{40 + 2}\""),
            (Lang::Php, "<?php echo \"hi \" . (40 + 2) . \"\\n\";"),
            (Lang::Perl, "print \"hi \", 40 + 2, \"\\n\";"),
            (Lang::Lua, "print(\"hi \" .. 40 + 2)"),
            (Lang::Go, "import \"fmt\"\n\nfunc main() { fmt.Println(\"hi\", 40+2) }"),
            (Lang::Rust, "println!(\"hi {}\", 40 + 2);"),
            (Lang::Swift, "print(\"hi\", 40 + 2)"),
            (Lang::C, "#include <stdio.h>\nint main(void) { printf(\"hi %d\\n\", 40 + 2); return 0; }"),
            (Lang::Cpp, "#include <iostream>\nint main() { std::cout << \"hi \" << 40 + 2 << \"\\n\"; }"),
            (Lang::Java, "class Main { public static void main(String[] a) { System.out.println(\"hi \" + (40 + 2)); } }"),
        ];
        let runs: Vec<_> = cases.iter().filter(|(l, _)| engine_for(*l).is_some()).map(|(l, c)| (*l, Run::start(*l, c, None))).collect();
        for (lang, run) in &runs {
            let deadline = Instant::now() + Duration::from_secs(120);
            while run.running() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            let text = run.text();
            // macOS ships a `java` that only says no JDK is installed.
            if *lang == Lang::Java && text.contains("Unable to locate a Java Runtime") {
                continue;
            }
            assert_eq!(run.output().status, Status::Exited(0), "{lang:?}: {text}");
            assert_eq!(text, "hi 42\n", "{lang:?}");
        }
    }

    #[test]
    fn compile_errors_show_and_stop_reaches_the_built_program() {
        if engine_for(Lang::C).is_none() {
            return;
        }
        let run = Run::start(Lang::C, "int main(void) { return nope; }", None);
        wait(&run);
        assert!(matches!(run.output().status, Status::Exited(c) if c != 0));
        assert!(run.output().lines.iter().any(|l| l.stderr && l.text.contains("nope")), "{}", run.text());

        let run = Run::start(Lang::C, "#include <stdio.h>\nint main(void) { puts(\"tick\"); fflush(stdout); for (;;) {} }", None);
        let deadline = Instant::now() + Duration::from_secs(30);
        while run.output().lines.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(run.running());
        run.stop();
        wait(&run);
        assert_eq!(run.output().status, Status::Killed);
    }

    #[test]
    fn clean_strips_escapes_and_carriage_returns() {
        assert_eq!(clean("\u{1b}[32mok\u{1b}[0m"), "ok");
        assert_eq!(clean("10%\r50%\r100%"), "100%");
        assert_eq!(clean("a\tb"), "a   b");
        assert_eq!(clean("\u{1b}]8;;http://x\u{7}link\u{1b}]8;;\u{7}"), "link");
        assert_eq!(clean("line\r"), "line");
    }

    #[test]
    fn scratch_dirs_are_new_and_private() {
        let a = scratch_dir().unwrap();
        let b = scratch_dir().unwrap();
        assert_ne!(a, b);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
        std::fs::remove_dir(&a).unwrap();
        std::fs::remove_dir(&b).unwrap();
    }

    #[test]
    fn output_is_capped() {
        let run = Run::finished("node", Vec::new(), Status::Exited(0));
        let mut o = run.output();
        for _ in 0..MAX_LINES + 5 {
            o.push(false, b"x");
        }
        assert_eq!(o.lines.len(), MAX_LINES);
        assert!(o.truncated);
    }

    #[test]
    fn runs_javascript_and_typescript_when_a_runtime_is_installed() {
        if engine_for(Lang::Ts).is_none() {
            eprintln!("skipped: no JavaScript runtime");
            return;
        }
        let run = Run::start(Lang::Ts, "const n: number = 41;\nconsole.log('sum', n + 1);\nconsole.error('warned');\n", None);
        wait(&run);
        let o = run.output();
        assert_eq!(o.status, Status::Exited(0), "{:?}", o.lines);
        assert!(o.lines.contains(&Line { stderr: false, text: "sum 42".into() }), "{:?}", o.lines);
        assert!(o.lines.contains(&Line { stderr: true, text: "warned".into() }), "{:?}", o.lines);
        drop(o);

        let run = Run::start(Lang::Js, "await Promise.resolve();\nprocess.exit(3);\n", None);
        wait(&run);
        assert_eq!(run.output().status, Status::Exited(3));
    }

    #[test]
    fn stop_ends_a_script_that_never_exits() {
        if engine_for(Lang::Js).is_none() {
            return;
        }
        let run = Run::start(Lang::Js, "console.log('tick'); setInterval(() => {}, 1000);\n", None);
        let deadline = Instant::now() + Duration::from_secs(20);
        while run.output().lines.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(run.running());
        run.stop();
        wait(&run);
        assert_eq!(run.output().status, Status::Killed);
    }
}
