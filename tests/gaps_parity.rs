//! The fixture projects of what scarp once listed as known gaps, each run through both tools
//! by `test/compat/run.rb` at the hint level: every diagnostic Steep reports must be one
//! scarp reports, and scarp must report nothing more. The runner compares as the compat
//! numbers do (an `UnexpectedError` by its first line), in a temporary `SCARP_COMPAT_TMP`
//! so the shared corpus results stay as they are. It runs Steep, so it skips where
//! `bundle exec steep` is not available.

use std::path::{Path, PathBuf};
use std::process::Command;

fn steep_available() -> bool {
    Command::new("bundle")
        .args(["exec", "steep", "version"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs the compat runner on `test/fixtures/<fixture>` and returns how many diagnostics Steep
/// reported, after asserting scarp reported exactly those.
fn compat(fixture: &str) -> Option<usize> {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return None;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp: PathBuf =
        std::env::temp_dir().join(format!("scarp-gaps-{fixture}-{}", std::process::id()));
    let out = Command::new("bundle")
        .args(["exec", "ruby", "test/compat/run.rb", "--refresh", "--show"])
        .args([
            "--severity-level",
            "hint",
            "--scarp",
            env!("CARGO_BIN_EXE_scarp"),
        ])
        .arg(root.join("test/fixtures").join(fixture))
        .env("SCARP_COMPAT_TMP", &tmp)
        .env("BUNDLE_GEMFILE", root.join("Gemfile"))
        .current_dir(root)
        .output()
        .unwrap();
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).unwrap();
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let summary = text
        .lines()
        .find(|l| l.starts_with("projects "))
        .unwrap_or_else(|| panic!("no summary: {text}{}", String::from_utf8_lossy(&out.stderr)));
    // `projects 1, matched M / S, extra E`
    let numbers: Vec<usize> = summary
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect();
    let [_, matched, steep, extra] = numbers[..] else {
        panic!("unexpected summary {summary}");
    };
    assert!(matched == steep && extra == 0, "{text}");
    Some(steep)
}

/// `# resolve-type-names: false` on a file's first line keeps its names as written.
#[test]
fn resolve_type_names_directive() {
    if let Some(n) = compat("resolve_type_names") {
        assert!(n >= 10, "Steep reports {n} diagnostics");
    }
}

/// The directive is part of a file's tree: `rbs-dump` prints it as the gem's tree does.
#[test]
fn resolve_type_names_directive_tree() {
    if !steep_available() {
        eprintln!("skipped: the rbs gem is not installed (run `bundle install`)");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sig = root.join("test/fixtures/resolve_type_names/sig");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&sig)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    for file in files {
        let gem = Command::new("bundle")
            .args(["exec", "ruby", "test/support/rbs_dump.rb"])
            .arg(&file)
            .current_dir(root)
            .output()
            .unwrap();
        let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
            .arg("rbs-dump")
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&ours.stdout),
            String::from_utf8_lossy(&gem.stdout),
            "{}",
            file.display()
        );
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Runs `command check` in `dir` with `args`, saving into `file`.
fn save(command: &[&str], dir: &Path, file: &Path, args: &[&str]) {
    let out = Command::new(command[0])
        .args(&command[1..])
        .arg("check")
        .args(args)
        .arg(format!("--save-expectations={}", file.display()))
        .env(
            "BUNDLE_GEMFILE",
            concat!(env!("CARGO_MANIFEST_DIR"), "/Gemfile"),
        )
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        file.is_file(),
        "{command:?} saved nothing: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `--save-expectations` into a file that exists keeps the entries of files the run did not
/// check, replaces those it checked, and drops those it checked and found nothing in. The
/// file both tools start from is one Steep saved on an earlier state of the project, at the
/// hint level, so it holds what Psych writes: block scalars, quoted messages, `lib-x/` before
/// `lib/`'s files as `Pathname`s sort.
#[test]
fn save_expectations_merges_into_an_existing_file() {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir: PathBuf =
        std::env::temp_dir().join(format!("scarp-save-expectations-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/save_expectations"
        )),
        &dir,
    );
    let steep = ["bundle", "exec", "steep"];
    let scarp = [env!("CARGO_BIN_EXE_scarp")];
    let seed = dir.join("seed.yml");
    save(&steep, &dir, &seed, &["--severity-level=hint"]);
    let seed_text = std::fs::read_to_string(&seed).unwrap();
    assert!(
        seed_text.contains("lib/gone.rb") && seed_text.contains("|"),
        "{seed_text}"
    );

    std::fs::remove_file(dir.join("lib/gone.rb")).unwrap();
    std::fs::write(dir.join("lib/fixed.rb"), "1 + 1\n").unwrap();
    std::fs::write(dir.join("lib/changed.rb"), "\"a\".bar\n:c.baz\n").unwrap();
    for args in [&[][..], &["--severity-level=hint"][..]] {
        let ours = dir.join("scarp.yml");
        let theirs = dir.join("steep.yml");
        std::fs::copy(&seed, &ours).unwrap();
        std::fs::copy(&seed, &theirs).unwrap();
        save(&steep, &dir, &theirs, args);
        save(&scarp, &dir, &ours, args);
        let (theirs, ours) = (
            std::fs::read_to_string(&theirs).unwrap(),
            std::fs::read_to_string(&ours).unwrap(),
        );
        assert!(theirs.contains("lib/gone.rb") && !theirs.contains("lib/fixed.rb"));
        assert_eq!(ours, theirs, "{args:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A library that does not parse, or whose classes' ancestors fail, makes each Ruby file of
/// the target report `Ruby::LibraryRBSError` where Steep's signature status says so, and
/// leaves the target on the core alone where the project's signature files load after it.
#[test]
fn library_rbs_errors() {
    if let Some(n) = compat("library_rbs_error") {
        assert!(n >= 12, "Steep reports {n} diagnostics");
    }
}

/// Ruby source in another encoding than UTF-8: a magic comment's encoding is converted to
/// UTF-8 as the parser gem converts it, an ASCII-8BIT source counts bytes, and a file Ruby
/// cannot convert has no data. Both the diagnostics and the trees must be Steep's.
#[test]
fn sources_in_other_encodings() {
    if let Some(n) = compat("encodings") {
        assert!(n >= 25, "Steep reports {n} diagnostics");
    }
    if !steep_available() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<String> = std::fs::read_dir(root.join("test/fixtures/encodings/lib"))
        .unwrap()
        .map(|e| e.unwrap().path().to_string_lossy().into_owned())
        .collect();
    files.sort();
    let gem = Command::new("bundle")
        .args(["exec", "ruby", "test/support/ruby_dump.rb"])
        .args(&files)
        .env("LANG", "C.UTF-8")
        .current_dir(root)
        .output()
        .unwrap();
    let ours = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .arg("ruby-dump")
        .args(&files)
        .output()
        .unwrap();
    assert!(
        gem.status.success(),
        "{}",
        String::from_utf8_lossy(&gem.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ours.stdout),
        String::from_utf8_lossy(&gem.stdout)
    );
}

/// Selecting files limits both the jobs and the entries replaced in an existing baseline.
/// The signatures not selected still define the methods the selected Ruby files call.
#[test]
fn check_selected_files() {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir = std::env::temp_dir().join(format!("scarp-selected-files-{}", std::process::id()));
    copy_dir(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/test/fixtures/save_expectations"
        )),
        &dir,
    );
    std::fs::write(
        dir.join("sig/book.rbs"),
        "class Book\n  def title: () -> String\nend\n",
    )
    .unwrap();
    std::fs::write(dir.join("lib/a.rb"), "Book.new.title.missing\n").unwrap();
    let ours = dir.join("scarp.yml");
    let theirs = dir.join("steep.yml");
    let steep = ["bundle", "exec", "steep"];
    let scarp = [env!("CARGO_BIN_EXE_scarp")];
    let args = [
        "./lib/a.rb",
        "lib/changed.rb",
        "--jobs=1",
        "sig/desk.rbs",
        "--severity-level=hint",
    ];
    save(&steep, &dir, &theirs, &args);
    save(&scarp, &dir, &ours, &args);
    let expected = std::fs::read_to_string(&theirs).unwrap();
    assert!(
        expected.contains("::String") && expected.contains("sig/desk.rbs"),
        "{expected}"
    );
    assert!(expected.contains("lib/changed.rb") && !expected.contains("lib/fixed.rb"));
    assert_eq!(std::fs::read_to_string(&ours).unwrap(), expected);

    std::fs::write(dir.join("lib/a.rb"), "Book.new.title\n").unwrap();
    let args = [
        "--jobs=1",
        "lib/a.rb",
        "sig/desk.rbs",
        "--severity-level=hint",
    ];
    save(&steep, &dir, &theirs, &args);
    save(&scarp, &dir, &ours, &args);
    let expected = std::fs::read_to_string(&theirs).unwrap();
    assert!(
        !expected.contains("lib/a.rb") && expected.contains("lib/changed.rb"),
        "{expected}"
    );
    assert_eq!(std::fs::read_to_string(&ours).unwrap(), expected);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A logical expression on the right of another condition keeps its branch environments.
/// A plain false operand must still leave the true branch unreachable.
#[test]
fn nested_logical_operands() {
    if let Some(n) = compat("logical_operands") {
        assert!(n > 0, "the unreachable branch must still be diagnosed");
    }
}

/// Project-wide checks can validate signatures alone or check Ruby against those signatures
/// without reporting their validation diagnostics. Explicit files override those switches.
#[test]
fn check_code_and_signatures_separately() {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let dir = std::env::temp_dir().join(format!("scarp-file-kinds-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::create_dir_all(dir.join("sig")).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  signature 'sig'\n  check 'lib'\n  group :typed do\n    check 'lib/a.rb'\n  end\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("sig/desk.rbs"),
        "class Desk\n  def lamp: () -> Lamp\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("sig/table.rbs"),
        "class Table\n  def height: () -> Integer\nend\n",
    )
    .unwrap();
    std::fs::write(dir.join("lib/a.rb"), "Table.new.height.unknown\n").unwrap();
    // Reuse the save file to catch stale entries when switching between groups or file kinds.
    for (args, ruby, signature) in [
        (&["--group=app.typed"][..], true, false),
        (&["--group=app"][..], false, true),
        (&["--no-type-check"][..], false, true),
        (&["--validate=skip"][..], true, false),
        (
            &[
                "--no-type-check",
                "--type-check",
                "--validate=skip",
                "--validate",
                "group",
            ][..],
            true,
            true,
        ),
        (&["--validate=project"][..], true, true),
        (&["--no-type-check", "--validate=skip"][..], false, false),
        (
            &[
                "--no-type-check",
                "--validate=skip",
                "lib/a.rb",
                "sig/desk.rbs",
            ][..],
            true,
            true,
        ),
    ] {
        let mut flags = vec!["--jobs=1", "--severity-level=hint"];
        flags.extend_from_slice(args);
        let theirs = dir.join("steep.yml");
        let ours = dir.join("scarp.yml");
        save(&["bundle", "exec", "steep"], &dir, &theirs, &flags);
        save(&[env!("CARGO_BIN_EXE_scarp")], &dir, &ours, &flags);
        let expected = std::fs::read_to_string(&theirs).unwrap();
        assert_eq!(expected.contains("lib/a.rb"), ruby, "{args:?}: {expected}");
        assert_eq!(
            expected.contains("sig/desk.rbs"),
            signature,
            "{args:?}: {expected}"
        );
        assert_eq!(
            std::fs::read_to_string(&ours).unwrap(),
            expected,
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Group files can be absent from saved expectations even when the console reports them.
/// Compare the diagnostic blocks directly, ignoring the order in which workers finish.
#[test]
fn check_groups() {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let run = |command: &[&str], args: &[&str]| {
        let output = Command::new(command[0])
            .args(&command[1..])
            .args(["check", "-j1", "--severity-level=hint"])
            .args(args)
            .current_dir(root.join("test/fixtures/check_groups"))
            .env("BUNDLE_GEMFILE", root.join("Gemfile"))
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let mut diagnostics = text
            .split("\n\n")
            .filter(|block| block.contains("Diagnostic ID:"))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        diagnostics.sort();
        (output.status.code(), diagnostics)
    };
    for (args, count) in [
        (&["--group=app.tests"][..], 2),
        (&["--group=app"][..], 2),
        (&["--group=app.*"][..], 4),
        (&["--group", "app.tests", "--group=other"][..], 3),
        (&["--group=app.tests", "--validate=project"][..], 4),
        (&["--group=app", "--validate=project"][..], 3),
        (&["--group=missing", "--validate=project"][..], 0),
        (&["--group=app.tests", "--validate=skip"][..], 1),
        (&["--group=app.tests", "--no-type-check"][..], 1),
        (&["--group=app", "test/b.rb", "spec-sig/box.rbs"][..], 2),
    ] {
        let expected = run(&["bundle", "exec", "steep"], args);
        assert_eq!(expected.0, Some(i32::from(count > 0)), "{args:?}");
        assert_eq!(expected.1.len(), count, "{args:?}: {expected:?}");
        assert_eq!(
            run(&[env!("CARGO_BIN_EXE_scarp")], args),
            expected,
            "{args:?}"
        );
    }
}

/// Checking Enumerable's self type needs a singleton definition. Its duplicate method
/// can belong to the core or the project. A later declaration must still be checked.
#[test]
fn mixin_duplicate() {
    if let Some(n) = compat("mixin_duplicate") {
        assert_eq!(
            n, 5,
            "the Ruby call, both places of the project duplicate and of the core one, and the later missing type"
        );
    }
}

/// What Steep 2.2 changed: the values of `break` and `next`, records narrowed by a key,
/// `def obj.name` where `obj` is untyped, a module whose self type is `singleton(C)`, names
/// nothing declares, and a library that names a class the project declares.
#[test]
fn steep_2_2() {
    if let Some(n) = compat("steep_2_2") {
        assert!(
            n > 150,
            "{n} diagnostics: the fixture stopped producing its cases"
        );
    }
}

/// `--validate=library` validates external library signatures alongside project code and
/// signatures, matching Steep for `--no-type-check`, multi-target runs, path display, and
/// `--save-expectations`.
#[test]
fn validate_library_parity() {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let gemfile = Path::new(env!("CARGO_MANIFEST_DIR")).join("Gemfile");
    let dir = std::env::temp_dir().join(format!("scarp-validate-lib-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["lib", "test", "app", "vendor/foo/1.0"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n\
         \x20 repo_path \"vendor\"\n\
         \x20 library \"foo\"\n\
         \x20 check \"lib\"\n\
         \x20 group :tests do\n\
         \x20   check \"test\"\n\
         \x20 end\n\
         end\n\
         target :extra do\n\
         \x20 repo_path \"vendor\"\n\
         \x20 library \"foo\"\n\
         \x20 check \"app\"\n\
         end\n",
    )
    .unwrap();
    std::fs::write(dir.join("lib/a.rb"), "1.unknown\n").unwrap();
    std::fs::write(dir.join("test/b.rb"), "\"x\".unknown\n").unwrap();
    std::fs::write(dir.join("app/c.rb"), "2\n").unwrap();
    std::fs::write(
        dir.join("vendor/foo/1.0/foo.rbs"),
        "class Widget\n  def foo: () -> Missing\nend\n",
    )
    .unwrap();

    let run = |command: &[&str], args: &[&str]| {
        let output = Command::new(command[0])
            .args(&command[1..])
            .args(["check", "-j1", "--severity-level=hint"])
            .args(args)
            .env("BUNDLE_GEMFILE", &gemfile)
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .current_dir(&dir)
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let mut diagnostics = text
            .split("\n\n")
            .filter(|block| block.contains("Diagnostic ID:"))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        diagnostics.sort();
        (output.status.code(), diagnostics)
    };

    for (args, count) in [
        (&["--validate=library"][..], 4),
        (&["--no-type-check", "--validate=library"][..], 2),
        (&["--group=app", "--validate=library"][..], 2),
        (
            &["--group=app", "--no-type-check", "--validate=library"][..],
            1,
        ),
    ] {
        let expected = run(&["bundle", "exec", "steep"], args);
        assert_eq!(expected.0, Some(1), "{args:?}");
        assert_eq!(expected.1.len(), count, "{args:?}: {expected:?}");
        assert_eq!(
            run(&[env!("CARGO_BIN_EXE_scarp")], args),
            expected,
            "{args:?}"
        );
    }

    // `--save-expectations` must exclude external library diagnostics, matching Steep.
    let steep_exp = dir.join("steep.yml");
    let scarp_exp = dir.join("scarp.yml");
    for (cmd, out) in [
        (&["bundle", "exec", "steep"][..], &steep_exp),
        (&[env!("CARGO_BIN_EXE_scarp")][..], &scarp_exp),
    ] {
        let status = Command::new(cmd[0])
            .args(&cmd[1..])
            .args([
                "check",
                "-j1",
                "--severity-level=hint",
                "--validate=library",
                &format!("--save-expectations={}", out.display()),
            ])
            .env("BUNDLE_GEMFILE", &gemfile)
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success(), "{cmd:?} save-expectations failed");
    }
    let steep_yaml = std::fs::read_to_string(&steep_exp).unwrap();
    let scarp_yaml = std::fs::read_to_string(&scarp_exp).unwrap();
    assert!(!scarp_yaml.contains("vendor/foo/1.0/foo.rbs"));
    assert_eq!(scarp_yaml, steep_yaml);

    let _ = std::fs::remove_dir_all(&dir);
}

/// A public method of one member of an intersection stays over a private one of another.
#[test]
fn intersections() {
    if let Some(n) = compat("intersections") {
        assert!(n >= 12, "Steep reports {n} diagnostics");
    }
}

/// `-e`, `--format=github`, and `--with-expectations` print what Steep prints, and
/// `--save-expectations` with explicit paths clears the entries Steep clears.
#[test]
fn console_options() {
    if !steep_available() {
        eprintln!("skipped: steep is not installed (run `bundle install`)");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("scarp-console-options-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&root.join("test/fixtures/save_expectations"), &dir);
    let steep = ["bundle", "exec", "steep"];
    let scarp = [env!("CARGO_BIN_EXE_scarp")];
    let seed = dir.join("seed.yml");
    save(&steep, &dir, &seed, &["-j1", "--severity-level=hint"]);
    std::fs::write(dir.join("lib/fixed.rb"), "1 + 1\n").unwrap();
    std::fs::write(dir.join("lib/changed.rb"), "\"a\".bar\n:c.baz\n").unwrap();

    // Steep's heading and progress dots, and the emoji it draws at random, are left out.
    let run = |command: &[&str], args: &[&str]| {
        let output = Command::new(command[0])
            .args(&command[1..])
            .args(["check", "-j1"])
            .args(args)
            .current_dir(&dir)
            .env("BUNDLE_GEMFILE", root.join("Gemfile"))
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let mut body = text.as_str();
        if body.starts_with("# Type checking") {
            body = body.split_once("\n\n").unwrap().1;
        }
        if let Some((dots, rest)) = body.split_once("\n\n")
            && !dots.is_empty()
            && dots.chars().all(|c| c == '.' || c == 'F')
        {
            body = rest;
        }
        let body = match body.split_once("No type error detected.") {
            Some((before, _)) => format!("{before}No type error detected.\n"),
            None => body.to_string(),
        };
        (output.status.code(), body)
    };
    for (args, status, shown) in [
        (&["-e", "1.foo"][..], 1, "(expression):1:2"),
        (&["--expression=1"][..], 0, "No type error"),
        // The project's own signatures are not read.
        (&["-e", "Desk.new"][..], 1, "UnknownConstant"),
        (
            &["-e", "1+", "-e", "2.x"][..],
            1,
            "Syntax error in (expression:0)",
        ),
        (
            &["-e", "[].y", "--severity-level=hint", "--format=github"][..],
            1,
            "::warning file=(expression)",
        ),
        // An ignore comment is not read in an expression.
        (&["-e", "1.x # steep:ignore"][..], 1, "NoMethod"),
        (&["-e", "1", "lib/a.rb"][..], 1, ""),
        (
            &["--format=github", "lib/changed.rb"][..],
            1,
            "::error file",
        ),
        (&["--with-expectations=seed.yml"][..], 1, "unexpected"),
        (
            &["--with-expectations=seed.yml", "--severity-level=hint"][..],
            1,
            "- lib/fixed.rb",
        ),
        (
            &[
                "--with-expectations=seed.yml",
                "--severity-level=hint",
                "lib/a.rb",
                "sig/desk.rbs",
            ][..],
            0,
            "Expectations satisfied:",
        ),
        (
            &["--with-expectations=seed.yml", "lib/changed.rb"][..],
            1,
            "- sig/desk.rbs",
        ),
    ] {
        let expected = run(&steep, args);
        assert_eq!(expected.0, Some(status), "{args:?}: {}", expected.1);
        assert!(expected.1.contains(shown), "{args:?}: {}", expected.1);
        assert_eq!(run(&scarp, args), expected, "{args:?}");
    }

    for path in ["lib/a.rb", "./lib/a.rb", "lib", "sig/desk.rbs"] {
        let (ours, theirs) = (dir.join("scarp.yml"), dir.join("steep.yml"));
        std::fs::copy(&seed, &ours).unwrap();
        std::fs::copy(&seed, &theirs).unwrap();
        save(&steep, &dir, &theirs, &["-j1", path]);
        save(&scarp, &dir, &ours, &["-j1", path]);
        assert_eq!(
            std::fs::read_to_string(&ours).unwrap(),
            std::fs::read_to_string(&theirs).unwrap(),
            "{path}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
