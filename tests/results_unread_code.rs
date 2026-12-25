//! Steep has no rule for `case ... in`, so the checker looks at none of its branches. They run
//! all the same: an exit or a write there is a row with no type, and no reader takes the rows
//! it sees for all of them.
use std::process::Command;

#[test]
fn exits_and_writes_in_unread_branches_have_no_type() {
    let dir = std::env::temp_dir().join(format!("scarp-unread-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Steepfile"),
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("p.rb"),
        "class P
  def leaves(x)
    case x
    in Integer then return 1
    in Symbol then [1].each { return 2 }
    in Float then -> { return 3 }.call
    in Array then lambda { return 4 }
    end
    \"s\"
  end

  def writes(x)
    case x
    in Integer then @kept = 1
    in Symbol then @kept ||= 2
    in Float then local = 3
    end
    @kept = \"s\"
    nil
  end

  def seen(x)
    return 1 if x
    \"s\"
  end
end
",
    )
    .unwrap();
    std::fs::write(
        dir.join("p.rbs"),
        "class P
  @kept: untyped
  def leaves: (untyped) -> untyped
  def writes: (untyped) -> untyped
  def seen: (untyped) -> untyped
end
",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--format=json", "--results"])
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    if String::from_utf8_lossy(&out.stderr).contains("installed") {
        eprintln!("skipped: {}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let untyped = "{\"type\":\"untyped\"}";
    // The two lambdas keep their own returns.
    for (method, returns) in [
        ("leaves", format!("[{untyped},{untyped}]")),
        ("writes", "[]".to_string()),
        ("seen", "[{\"type\":\"::Integer\"}]".to_string()),
    ] {
        let row = text
            .split("{\"start\":")
            .find(|s| {
                s.contains(&format!("\"method_name\":\"{method}\"")) && s.contains("\"body_type\"")
            })
            .unwrap_or_else(|| panic!("no result for {method} in {text}"));
        assert!(row.contains(&format!("\"returns\":{returns}")), "{row}");
    }
    let writes: Vec<&str> = text
        .split("{\"start\":")
        .filter(|s| s.contains("\"name\":\"@kept\"") || s.contains("\"name\":\"local\""))
        .collect();
    assert_eq!(writes.len(), 4, "{text}");
    assert_eq!(
        writes
            .iter()
            .filter(|s| s.contains("\"type\":\"untyped\""))
            .count(),
        3,
        "{text}"
    );
}
