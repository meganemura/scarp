//! A direct rightward assignment binds the entire value, in a file and with -e.
use std::process::Command;

#[test]
fn a_local_takes_the_type_of_the_matched_value() {
    let dir = std::env::temp_dir().join(format!("scarp-pattern-writes-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n check 'p.rb'\nend\n",
    )
    .unwrap();
    let cases = [
        r#"v = 1; "xyz" => v; v.upcase"#,
        r#"v = "xyz"; 1 => v; v.upcase"#,
        r#"v = 1; ["xyz"] => [v]; v.upcase"#,
        r#"v = 1; "xyz" in v; v.upcase"#,
        r#"v = 1; "xyz" => v; v = 1; v.upcase"#,
        r#"v = 1; /(?<v>.+)/ =~ "xyz"; v.upcase"#,
        r#"1 => v; ["s"] => [v]; v.upcase"#,
        r#"1 => v; "s" in v; v.upcase"#,
        r#"1 => v; /(?<v>.+)/ =~ "s"; v.upcase"#,
        r#"1 => v; "s" => v; v.upcase"#,
        r#"1 => v; 1.times { v = "s"; v.upcase }"#,
        r#"1 => v; ["s"].each { |s| v = s; v.upcase }"#,
        r#"1 => v; def (begin; ["s"] => [v]; Object; end).foo; end; v.upcase"#,
        r#"["s", 1].first => v; v.upcase"#,
        r#"["s", 1][0] => v; v.upcase"#,
        r#"v = "s"; 1 => v; send(:eval, "v='s'"); v.upcase"#,
        r#"v = "s"; 1 => v; __send__(:eval, "v='s'"); v.upcase"#,
        r#"v = "s"; 1 => v; method(:eval).call("v='s'"); v.upcase"#,
        r#"1 => v; ["s", v].first.upcase"#,
        r#"1 => v; y = ["s", v].first; y.upcase"#,
        r#"1 => v; v = ["s", v].first; v.upcase"#,
    ];
    let source: String = cases
        .iter()
        .enumerate()
        .map(|(i, body)| format!("def example{i}; {body}; end\n"))
        .collect();
    std::fs::write(dir.join("p.rb"), source).unwrap();

    for expressions in [false, true] {
        for enabled in [false, true] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_scarp"));
            cmd.current_dir(&dir)
                .args(["check", "--severity-level=error"]);
            if enabled {
                cmd.arg("--pattern-writes");
            }
            if expressions {
                for body in cases {
                    cmd.args(["-e", body]);
                }
            }
            let out = cmd.output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("is not installed") {
                eprintln!("skipped: {err}");
                std::fs::remove_dir_all(&dir).unwrap();
                return;
            }
            let text = String::from_utf8(out.stdout).unwrap();
            assert_eq!(out.status.code(), Some(1), "{err} {text}");
            assert_eq!(text.matches("Ruby::NoMethod").count(), 5, "{text}");
            for i in 0..cases.len() {
                let place = if expressions {
                    format!("(expression:{i}):")
                } else {
                    format!("p.rb:{}:", i + 1)
                };
                let reported = text.lines().any(|line| line.starts_with(&place));
                assert_eq!(
                    reported,
                    (2..6).contains(&i) || i == usize::from(enabled),
                    "{text}"
                );
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
