//! A call's recorded union must not take its order from an earlier file.
use std::process::Command;

#[test]
fn union_calls_do_not_depend_on_the_previous_file() {
    let dir = std::env::temp_dir().join(format!("scarp-call-order-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"a.rb\", \"b.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    std::fs::write(dir.join("p.rbs"), "class Basket\n  def a: (Array[String] | Array[Integer]) -> void\n  def b: (Array[Integer] | Array[String]) -> void\nend\n").unwrap();
    for name in ["a", "b"] {
        std::fs::write(
            dir.join(format!("{name}.rb")),
            format!(
                "class Basket\n  def {name}(xs) = xs.each_with_index.map {{ |pair| pair }}\nend\n"
            ),
        )
        .unwrap();
    }
    let run = |files: [&str; 2]| {
        let output = Command::new(env!("CARGO_BIN_EXE_scarp"))
            .args([
                "check",
                "--format=json",
                "--calls",
                "--exact-joins",
                "--jobs=1",
            ])
            .args(files)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let mut rows: Vec<_> = text
            .lines()
            .filter(|line| {
                line.contains("\"method_name\":\"map\"") && line.contains("::Enumerator[")
            })
            .map(|line| line.trim_end_matches(',').to_owned())
            .collect();
        assert_eq!(rows.len(), 2);
        rows.sort();
        rows
    };
    let forward = run(["a.rb", "b.rb"]);
    let backward = run(["b.rb", "a.rb"]);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(forward, backward);
}
