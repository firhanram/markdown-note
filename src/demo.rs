//! Named states for headless snapshots (`--scene NAME --snap out.png`). They never touch disk.

use crate::app::{App, Mode, Overlay};
use crate::runner::{Line, Run, Status};
use crate::store;

const DOCKER: &str = "# Docker\n\nRun a container:\n\n```sh\ndocker run --rm -it -p 8080:80 nginx\n```\n\n- [x] Install Docker\n- [ ] Learn compose\n";
const SHELL: &str = "# Shell Commands\n\n| Command | Does |\n| --- | --- |\n| `ls -la` | list files |\n| `grep -rn` | search |\n";
const SCRIPTS: &str = "# Scratchpad\n\nTotals for the trip:\n\n```ts\ntype Item = { name: string; cost: number };\nconst items: Item[] = [\n  { name: \"train\", cost: 42 },\n  { name: \"hotel\", cost: 180 },\n];\nconst total = items.reduce((sum, i) => sum + i.cost, 0);\nconsole.log(\"total:\", total);\nconsole.table(items);\n```\n\nAnd one that fails:\n\n```js\nconsole.log(\"before\");\nthrow new Error(\"nope\");\n```\n\n```js\nconsole.log(\"not run yet\");\n```\n";
const CALLOUTS: &str = "# Trip notes\n\n> [!NOTE]\n> The train leaves at **9:40**.\n\n> [!TIP] Pack light\n> - [ ] Charger\n> - [x] Passport\n\n> [!WARNING]\n> The museum is closed on Mondays.\n\nA plain quote stays a quote:\n\n> Travel is the only thing you buy that makes you richer.\n";
const IDEAS: &str = "## Weekend ideas\n\n1. Hike the ridge trail\n2. Try the **new** ramen place\n3. Finish *the book*\n";

fn seed(s: &mut App) {
    s.load_demo(vec![
        ("welcome", store::WELCOME),
        ("docker", DOCKER),
        ("shell", SHELL),
        ("ideas", IDEAS),
    ]);
}

fn typed(s: &mut App, body: &str) {
    s.editor.replace_text(body.to_owned());
    s.editor.focused = true;
    s.editor.set_caret(body.len());
    s.rev += 1;
    s.refresh_slash();
}

type Scene = (&'static str, fn(&mut App));

pub const SCENES: &[Scene] = &[
    ("welcome", |s| seed(s)),
    ("empty", |s| {
        seed(s);
        s.load_demo(vec![("empty", "")]);
    }),
    ("slash", |s| {
        seed(s);
        typed(s, "# Goals\n\nShip the notes app this week.\n\n/");
    }),
    ("slash-table", |s| {
        seed(s);
        typed(s, "# Goals\n\n/ta");
    }),
    ("slash-diagram", |s| {
        seed(s);
        typed(s, "# Plan\n\n/flow");
    }),
    ("source", |s| {
        seed(s);
        s.mode = Mode::Source;
    }),
    ("read", |s| {
        seed(s);
        s.mode = Mode::Read;
    }),
    ("read-callouts", |s| {
        seed(s);
        s.load_demo(vec![("callouts", CALLOUTS)]);
        s.mode = Mode::Read;
    }),
    ("palette", |s| {
        seed(s);
        s.overlay = Overlay::Palette;
        s.query.focused = true;
    }),
    ("browse", |s| {
        seed(s);
        s.settings.pinned.push("docker".into());
        s.overlay = Overlay::Browse;
        s.query.focused = true;
    }),
    ("run", |s| {
        seed(s);
        s.load_demo(vec![("scripts", SCRIPTS)]);
        let out = |t: &str| Line { stderr: false, text: t.into() };
        let err = |t: &str| Line { stderr: true, text: t.into() };
        let table = [
            "┌───┬───────┬──────┐",
            "│   │ name  │ cost │",
            "├───┼───────┼──────┤",
            "│ 0 │ train │ 42   │",
            "│ 1 │ hotel │ 180  │",
            "└───┴───────┴──────┘",
        ];
        let mut lines = vec![out("total: 222")];
        lines.extend(table.iter().map(|l| out(l)));
        s.runs.insert("run-0".into(), Run::finished("bun", lines, Status::Exited(0)));
        let failed = vec![
            out("before"),
            err("file:///tmp/main.mjs:2"),
            err("throw new Error(\"nope\");"),
            err("Error: nope"),
            err("    at file:///tmp/main.mjs:2:7"),
        ];
        s.runs.insert("run-1".into(), Run::finished("node", failed, Status::Exited(1)));
        s.editor.set_caret(0);
    }),
    ("settings", |s| {
        seed(s);
        s.settings.theme = "tokyonight-storm".into();
    }),
    ("floating", |s| {
        seed(s);
        s.settings.floating = true;
    }),
];
