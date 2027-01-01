//! `--every-overload` leaves out a refusal that stands only on the overload that an untyped
//! argument chose, and keeps each that no overload makes right. `--split-arguments` types a call by
//! each member of an argument of a union type. Without the flags, the refusals are Steep's.
use std::process::Command;

/// A body, and whether its refusal stays with `--every-overload`.
const CHOICES: [(&str, bool); 164] = [
    ("box.at(x).upcase", false),
    ("box.at(*x).upcase", false),
    ("box.at(*x).nope", true),
    ("box.at(*[1]).upcase", true),
    ("box.at(1).upcase", true),
    ("box.at(x).nope", true),
    ("v = box.at(x); v.upcase", false),
    ("v = box.at(x); v.upcase; v.nope", true),
    ("v = box.at(x); w = v; w.upcase", false),
    ("box.all(x).each { |one| one.upcase }", false),
    ("box.all(x).each { |one| one.nope }", true),
    ("box.all(x).each { |one| one.nope, other = 1, 2 }", true),
    ("v = box.at(x); v = 1; v.upcase", true),
    // One value is no String and Integer at once.
    ("box.at(x).upcase + box.at(x).abs.to_s", true),
    ("box.pair(box.at(x), box.at(x))", true),
    ("[\"a\"].inject(\"\") { |sum, one| box.at(x) }", false),
    ("[1].inject(0) { |sum, one| box.at(x).to_s }", true),
    ("box.all(x).each(*[1, 2]) { 1 }", true),
    ("box.at(\"s\").succ.nope", true),
    // What is refused inside the list of a splat has nothing to do with its length.
    ("box.some(\"a\", *box.names)", false),
    ("box.some(\"a\", *box.nope)", true),
    ("box.some(\"a\", *box.names.first(\"two\"))", true),
    ("box.some(\"a\", *box.names.map { |one| one.nope })", true),
    ("box.some(*box.nope)", true),
    // A block gets the value of each member.
    ("box.each(c ? 1 : \"s\") { |one| one + 1 }", true),
    ("box.each(c ? 1 : \"s\") { |one| one.upcase }", true),
    ("box.each(c ? 1 : \"s\", &:succ)", false),
    ("box.each(c ? 1 : \"s\") { |one| one.to_s }", false),
    ("box.each(c ? 1 : \"s\") { |one| one.to_s; one.nope }", true),
    (
        "v = 1; box.each(c ? 1 : \"s\") { |one| v = one }; v.upcase",
        true,
    ),
    ("box.at(%w[red blue].find { |one| one == c } || 1)", false),
    ("/re/.match?(%w[red blue].find { |one| one == c })", false),
    ("/re/.match?(%w[red blue].find { |one| one.nope })", true),
    // One of the results has to fit what the code does with it.
    ("box.at(c ? 1 : \"s\").upcase", false),
    ("box.at(c ? 1 : \"s\").nope", true),
    ("box.each(c ? 1 : \"s\") { |one| one.to_s }.nope", true),
    ("v = box.at(c ? 1 : \"s\"); v.upcase; v.abs", true),
    // The block and what is done with the result get one value.
    ("box.each(x) { |one| one.upcase; one.abs }", true),
    (
        "box.each(x) { |one| one.upcase if c; one.abs if !c }",
        false,
    ),
    ("box.each(x) { |one| one.upcase }.abs", true),
    ("box.each(x) { |one| one.upcase }.upcase", false),
    ("box.each(x) { |one| one.upcase; one.nope }", true),
    ("v = box.at(x); v.upcase; v.abs", true),
    ("v = box.at(x); c ? v.upcase : v.abs", false),
    ("v = box.at(x); w = box.at(x.y); v.upcase; w.upcase", false),
    // Each overload refuses the first call, in other words.
    (
        "v = box.all(x); v.first(1, 2); v.map { |one| one.upcase }",
        true,
    ),
    // Only one member gives the nil.
    ("box.clean(c ? \"s\" : nil).upcase", false),
    ("box.some(box.clean(c ? \"s\" : nil))", false),
    // The call in front takes another overload together with the one that is asked about.
    (
        "v = box.give(x) { |one| one }; box.give(x) { |one| v }; (c ? v : \"s\").upcase",
        false,
    ),
    // What leaves the method or the block is not on the way to what follows it.
    ("v = box.at(x); return v.upcase if c; v.abs", false),
    ("v = box.at(x); raise v.upcase if c; v.abs", false),
    (
        "v = box.at(x); if c then puts(1); return v.upcase end; v.abs",
        false,
    ),
    (
        "v = box.at(x); case c when true then return v.upcase end; v.abs",
        false,
    ),
    ("v = box.at(x); c and return v.upcase; v.abs", false),
    ("box.each(x) { |v| next v.upcase if c; v.abs }", false),
    ("v = box.at(x); c && v.upcase || v.abs", false),
    ("v = box.at(x); return 1 unless v.upcase; v.abs", true),
    // Two blocks have a variable each, and a variable written again holds another value.
    (
        "[1].each { v = box.at(x); v.upcase }; [1].each { v = box.at(1); v.abs }",
        false,
    ),
    ("y = x; box.at(y).abs; y = x.to_s; box.at(y).upcase", false),
    ("y = x; box.at(y).upcase + box.at(y).abs.to_s", true),
    ("v = box.at(x); v.upcase; v -= 1; v", true),
    ("v = box.at(x); v.upcase; v &&= v.abs; v", true),
    // The same where the first overload is the one that leaves.
    ("v = box.at(x); c and return v.abs; v.upcase", false),
    ("v = box.at(x); c or return v.abs; v.upcase", false),
    ("v = box.at(x); w = v.abs if c; w || v.upcase", false),
    (
        "v = box.at(x); c && puts(v.abs); !c && puts(v.upcase)",
        false,
    ),
    (
        "v = box.at(x); return 1 if c && v.upcase.empty?; return 2 if c; v.abs",
        false,
    ),
    (
        "v = box.at(x); return 1 if v.upcase.empty?; return 2 if c; v.abs",
        true,
    ),
    (
        "v = box.at(x); if c then begin; return v.upcase; ensure; 1; end end; v.abs",
        false,
    ),
    ("v = box.at(x); Kernel.raise(v.upcase) if c; v.abs", false),
    // `next` leaves its block alone, and both sides of `||` run.
    ("v = box.at(x); [1].each { next v.upcase }; v.abs", true),
    ("box.each(x) { |v| v.upcase.empty? || v.abs }", true),
    ("v = box.at(x); v.upcase and return; v.abs", true),
    // `and return` leaves where it stands under a condition.
    (
        "v = box.at(x); puts(v.upcase) and return if c; v.abs",
        false,
    ),
    (
        "v = box.at(x); puts(v.abs) and return if c; v.upcase",
        false,
    ),
    (
        "v = box.at(x); if c then w = v.upcase; w and return end; v.abs",
        false,
    ),
    (
        "v = box.at(x); if c then w = v.abs; w and return end; v.upcase",
        false,
    ),
    ("v = box.at(x); c and v.upcase and return; v.abs", false),
    (
        "v = box.at(x); [1].each { v.upcase and next if c; v.abs }",
        false,
    ),
    (
        "v = box.at(x); [1].each { v.abs and next if c; v.upcase }",
        false,
    ),
    ("v = box.at(x); v.upcase rescue v.abs", false),
    ("v = box.at(x); v.abs rescue v.upcase", false),
    (
        "v = box.at(x); begin; return v.upcase; ensure; v.abs; end",
        true,
    ),
    // A block asks no more than a method does.
    (
        "[1].each { v = box.at(x); v.upcase if c; v.abs if !c }",
        false,
    ),
    (
        "v = box.at(x); [1].each { v.abs if c; v.upcase if !c }",
        false,
    ),
    (
        "v = box.at(x); [1].each { v.abs if c; c ? v.abs : v.upcase }",
        false,
    ),
    ("[1].each { v = box.at(x); v.upcase; v.abs }", true),
    // One that always runs is wrong with each other one.
    ("v = box.at(x); v.upcase; v.abs if c", true),
    ("v = box.at(x); v.abs if v.upcase", true),
    ("box.each(x) { |v| v.upcase; v.abs if c }", true),
    ("box.each(x) { |v| v.upcase && v.abs }", true),
    (
        "z = c ? 1 : \"s\"; v = box.at(z); z.is_a?(String) ? v.upcase : v.abs",
        false,
    ),
    (
        "z = c ? 1 : \"s\"; v = box.at(z); return v.upcase if z.is_a?(String); v.abs",
        false,
    ),
    // One behind a condition may write the variable again or leave in a way no text shows.
    ("v = box.at(x); v = v.upcase.size if c; v.abs", false),
    ("v = box.at(x); w = c ? v.upcase.size : v; w.abs", false),
    ("box.at(x).then { |v| c ? v.upcase.size : v }.abs", false),
    ("v = box.at(x); return 1 if c && v.upcase; v.abs", false),
    ("v = box.at(x); return 1 if c && v.abs; v.upcase", false),
    (
        "v = box.at(x); if c then puts(v.upcase); puts(1) end; v.abs",
        false,
    ),
    (
        "v = box.at(x); [1].each { v = v.upcase.size if c; v.abs }",
        false,
    ),
    (
        "v = box.at(x); w = (v.upcase rescue nil); w || v.abs",
        false,
    ),
    // The refused call is right, and a nil that a later one may meet is another matter.
    ("box.all(x).first.upcase", false),
    ("box.all(x).first.nope", true),
    ("box.all(x)[0, 2].map(&:upcase)", true),
    (
        "box.all(x).map { |one| c ? one : nil }.compact.map(&:upcase)",
        false,
    ),
    (
        "box.all(x).map { |one| c ? one : nil }.reject(&:nil?).map(&:upcase)",
        false,
    ),
    (
        "v = box.all(x); return if v.empty?; v.max_by(&:size).upcase",
        false,
    ),
    ("box.maybe(x).upcase", true),
    ("box.maybe(x).upcase.nope", true),
    ("box.some(box.maybe(x))", true),
    ("box.maybe(x).nope", true),
    ("v = box.all(x); v.max_by(&:size).nope", true),
    ("box.all(x).map { |one| c ? one : nil }.map(&:nope)", true),
    ("box.pair(1, box.maybe(x))", true),
    ("box.held(text: box.all(x).max_by(&:size)).abs", false),
    // Here a nil is all that comes.
    ("box.none(x).upcase", true),
    // A call may give another value each time.
    ("v = box.at(x.shift).abs; w = box.at(x.shift).upcase", false),
    ("v = box.at([x.pop]).abs; w = box.at(x.pop).upcase", true),
    (
        "v = box.at(@x).abs; box.names; w = box.at(@x).upcase",
        false,
    ),
    ("v = box.at(x).abs; w = box.at(x).upcase", true),
    (
        "v = box.at(x).abs; x = x.shift; w = box.at(x).upcase",
        false,
    ),
    // The elements of a list that wraps an untyped value are untyped.
    ("box.at(Array(x).first).upcase", false),
    ("Array(x).each { |one| box.at(one).upcase }", false),
    ("Array(x).nope", true),
    // What is wrong behind the refused call is wrong for a loop and a local too.
    ("for one in box.all(x) do one.nope end", true),
    ("for one in box.all(x) do one.upcase end", false),
    (
        "last = nil; box.all(x).each { |one| last = one }; last.nope",
        true,
    ),
    (
        "best = 0; box.all(x).each { |one| best = one.size }; best.nope",
        true,
    ),
    ("v = box.all(x); v += box.names if c; v.map(&:nope)", true),
    (
        "v = box.all(x); v += box.names if c; v.map(&:upcase)",
        false,
    ),
    // A nil in the way does not hide what is wrong behind it.
    ("box.all(x).max_by(&:size).upcase.nope", true),
    ("box.some(box.all(x).max_by(&:size)).nope", true),
    ("box.some(box.all(x).max_by(&:size)).upcase", false),
    // Where a value is one of several, the code around may know which.
    ("box.all(x).each_with_index.map { |one| one.upcase }", false),
    (
        "box.all(x).flat_map { |one| [one, 1] }.grep(String).map(&:upcase)",
        false,
    ),
    ("box.all(x).flat_map { |one| [one, 1] }.first(\"s\")", true),
    ("box.all(x).each_with_index.map { |one| one.nope }", true),
    ("box.all(x).flat_map { |one| [one, 1] }.first.nope", true),
    // A test says that the value may answer the name that it asks for, and no other one.
    (
        "box.all(x).map { |one| one.nope } if x.respond_to?(:each)",
        true,
    ),
    ("box.all(x).map(&:nope) if x.respond_to?(:map)", true),
    ("box.all(x).map { |one| one.nope } if defined?(Rails)", true),
    (
        "box.all(x).map { |one| one.nope if one.respond_to?(:nope) }",
        false,
    ),
    // The code tells one value from the other by the class of the argument.
    (
        "x.is_a?(Integer) ? box.all(x).abs : box.all(x).map { |one| one.upcase }",
        false,
    ),
    (
        "return box.all(x).abs if x.is_a?(Integer); box.all(x).map(&:upcase)",
        false,
    ),
    (
        "x.is_a?(Integer) ? box.all(x).abs : box.all(x).map { |one| one.nope }",
        true,
    ),
    (
        "x.is_a?(Integer) ? box.all(x).nope : box.all(x).map { |one| one.upcase }",
        true,
    ),
    // Or by the class of the result: no list gets behind the test.
    (
        "v = box.all(x); return v.first if v.is_a?(Array); v.nope",
        true,
    ),
    (
        "v = box.all(x); return v.first if v.is_a?(Array); box.at(v).upcase",
        true,
    ),
    (
        "v = box.all(x); case v when Array then v.first else v.nope end",
        true,
    ),
    ("v = box.all(x); v = 1 if v.is_a?(Array); v.nope", true),
    (
        "v = box.all(x); case v when Array then 1 else v.digits.map { |one| one.nope } end",
        true,
    ),
    (
        "v = box.all(x); return v.first if v.is_a?(Array); box.held(text: v).nope",
        true,
    ),
    (
        "v = box.all(x); return v.first if v.is_a?(Array); box.some([v].first)",
        true,
    ),
    // A test that may meet a nil has two ways too.
    (
        "v = c ? \"s\" : nil; if v.empty? then box.names.map { |one| one.nope } end",
        true,
    ),
    ("v = c ? \"s\" : nil; v.empty? && box.nope", true),
    // The value comes from what the other overload refuses.
    ("v = box.all(x); n = \"s\"; n = v.succ if c; n.upcase", true),
    ("v = box.all(x); box.some(c ? v.succ : \"s\")", true),
    ("v = box.all(x); n = c ? v.map(&:upcase) : v.succ; n", false),
    // The types rule out this way for each value.
    (
        "s = \"s\"; box.all(x).each { |one| one.upcase } if s.nil?",
        false,
    ),
    ("v = box.at(x); v.is_a?(String) ? v.nope : v", true),
    (
        "v = box.all(x); return v.first if v.is_a?(Array); s = \"s\"; s += v.succ; s",
        true,
    ),
    (
        "v = nil; box.all(x).each { |one| v = one if c }; v&.nope",
        true,
    ),
    // Each of five calls has to take another overload than its first.
    (
        "box.at(x.a) + box.at(x.b) + box.at(x.c) + box.at(x.d) + box.at(x.e) + \"-\"",
        false,
    ),
    (
        "box.at(x.a) + box.at(x.b) + box.at(x.c) + box.at(x.d) + box.at(1) + \"-\"",
        true,
    ),
];

/// A call that Steep refuses for a union, and the type that `--split-arguments` gives, or none
/// where the refusal stays.
const PARTS: [(&str, Option<&str>); 6] = [
    ("box.at(c ? 1 : \"s\")", Some("(::Integer | ::String)")),
    ("box.held(text: c ? \"s\" : nil)", Some("(::Integer | nil)")),
    ("box.at(c ? 1 : nil)", None),
    ("box.at(c ? 1 : :s)", None),
    ("box.each(c ? 1 : \"s\") { |one| one }", None),
    ("box.clean(c ? \"s\" : nil)", Some("(::String | nil)")),
];

const TYPES: &str = "class Box
  def at: (Integer) -> Integer | (String) -> String
  def all: (Integer) -> Integer | (String) -> Array[String]
  def held: (text: String) -> Integer | (text: nil) -> nil
  def text: () { () -> String } -> String
  def pair: (Integer, String) -> void
  def some: (String, ?String) -> String
  def names: () -> Array[String]
  def each: (Integer) { (Integer) -> untyped } -> Integer | (String) { (String) -> untyped } -> String
  def give: (Integer) { (Integer) -> Integer } -> Integer | (String) { (String) -> String } -> String
  def maybe: (Integer) -> Integer | (String) -> String?
  def none: (Integer) -> Integer | (String) -> nil
  def clean: (String) -> String | (nil) -> nil
end
";

/// The document of a check of `bodies`, each in a def on a line of its own, or none where the
/// signatures of Ruby are not installed.
fn check(name: &str, bodies: &[&str], flags: &[&str]) -> Option<String> {
    let dir = std::env::temp_dir().join(format!("scarp-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let write = |file: &str, text: String| std::fs::write(dir.join(file), text).unwrap();
    write(
        "Steepfile",
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n".into(),
    );
    let defs: String = bodies
        .iter()
        .enumerate()
        .map(|(i, body)| format!("def m{i}(box, x, c) = ({body})\n"))
        .collect();
    let sigs: String = (0..bodies.len())
        .map(|i| format!("  def m{i}: (Box, untyped, bool) -> untyped\n"))
        .collect();
    write("p.rb", format!("class P\n{defs}end\n"));
    write("p.rbs", format!("{TYPES}class P\n{sigs}end\n"));
    let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
        .args(["check", "--format=json", "--results"])
        .args(flags)
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    if said.contains("is not installed") {
        eprintln!("skipped: {said}");
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The bodies with a refusal of a value or of a method, by their place in the list.
fn refused(document: &str) -> Vec<usize> {
    let mut found: Vec<usize> = document
        .lines()
        .filter(|l| l.contains("{\"code\":\"Ruby::") && !l.contains("MethodDefinitionMissing"))
        .filter_map(|l| {
            let line = l.split("\"start\":{\"line\":").nth(1)?;
            line.split(',').next()?.parse::<usize>().ok()
        })
        .map(|line| line - 2)
        .collect();
    found.dedup();
    found
}

#[test]
fn a_refusal_goes_where_another_overload_makes_the_call_right() {
    let bodies = CHOICES.map(|(body, _)| body);
    let Some(plain) = check("every-overload-off", &bodies, &[]) else {
        return;
    };
    let all: Vec<usize> = (0..bodies.len()).collect();
    assert_eq!(refused(&plain), all, "{plain}");
    let weighed = check("every-overload-on", &bodies, &["--every-overload"]).unwrap();
    let stays: Vec<usize> = all.into_iter().filter(|i| CHOICES[*i].1).collect();
    assert_eq!(refused(&weighed), stays, "{weighed}");
}

#[test]
fn a_block_has_to_reach_the_result_that_another_overload_offers() {
    let bodies = [
        "box.text { n = box.at(x); raise unless n.is_a?(Integer); n }",
        "box.text { n = box.at(x); next 1 if n.is_a?(String); n }",
        "box.text { box.at(x).tap { |n| raise if n.is_a?(String) }.freeze }",
        "box.text { n = box.at(x); next 'ok' if n.is_a?(String); n }",
        "box.text { n = box.at(x); raise if n.is_a?(Integer); n }",
        "box.text { box.at(x) }",
        "box.text { n = box.at(x); -> { raise if n.is_a?(String) }; n }",
        "box.text { n = box.at(x); begin; raise if n.is_a?(String); rescue; end; n }",
        "box.text { n = box.at(x); 0.times { raise if n.is_a?(String) }; n }",
        "box.text { n = box.at(x); c &&= (raise if n.is_a?(String)); n }",
        "box.text { n = box.at(x); next 'ok' if c; raise if n.is_a?(String); n }",
        "box.text { n = box.at(x); c && (raise if n.is_a?(String)); n }",
    ];
    for (flags, expected) in [
        (&[][..], &[0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11][..]),
        (&["--every-overload"][..], &[0, 1, 2][..]),
    ] {
        let Some(document) = check("block-exits", &bodies, flags) else {
            return;
        };
        let blocks = document
            .lines()
            .filter(|line| line.contains("\"code\":\"Ruby::BlockBodyTypeMismatch\""))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(refused(&blocks), expected, "{blocks}");
    }
}

#[test]
fn a_call_is_typed_by_the_members_of_a_union() {
    let bodies = PARTS.map(|(body, _)| body);
    let Some(plain) = check("split-off", &bodies, &[]) else {
        return;
    };
    assert_eq!(refused(&plain), [0, 1, 2, 3, 4, 5], "{plain}");
    let split = check("split-on", &bodies, &["--split-arguments"]).unwrap();
    assert_eq!(refused(&split), [2, 3, 4], "{split}");
    for (i, (_, ty)) in PARTS.iter().enumerate() {
        let Some(ty) = ty else { continue };
        assert!(
            split
                .lines()
                .any(|l| l.contains(&format!("\"name\":\"m{i}\"")) && l.contains(ty))
                || split.contains(ty),
            "{split}"
        );
    }
}

/// A call keeps the types that go with a refusal of its def. `box.at(x)` gives a String on the one
/// path and an Integer on the other, where `nope` is refused.
#[test]
fn a_call_has_the_types_that_go_with_its_refusal() {
    let bodies = [
        "y = x; return box.at(y).upcase if c; v = box.at(y); v.nope",
        // One value on both paths.
        "v = box.at(x); return v.upcase if c; v.abs; v.succ.nope",
    ];
    let Some(document) = check(
        "every-overload-paths",
        &bodies,
        &["--every-overload", "--calls"],
    ) else {
        return;
    };
    assert_eq!(refused(&document), [0, 1], "{document}");
    assert!(
        document.contains("Type `::Integer` does not have method `nope`"),
        "{document}"
    );
}

/// The refusal names the call that is wrong whatever the value is, and the calls of the document
/// have the types that go with it.
#[test]
fn a_refusal_stands_at_the_call_that_no_overload_makes_right() {
    let bodies = ["box.all(x).map { |one| one.size }.first.nope"];
    let Some(document) = check(
        "every-overload-place",
        &bodies,
        &["--every-overload", "--calls"],
    ) else {
        return;
    };
    let said: Vec<&str> = document
        .lines()
        .filter(|l| l.contains("{\"code\":\"Ruby::NoMethod"))
        .collect();
    assert_eq!(said.len(), 1, "{document}");
    assert!(
        said[0].contains("Type `::Integer` does not have method `nope`"),
        "{document}"
    );
    assert!(
        document.contains("\"receiver_type\":\"::String\""),
        "{document}"
    );
}

/// A value wrapped into a list in one branch keeps its refusal for a mistake past the unsure
/// member lookup, while the right use stays silent.
#[test]
fn a_refusal_past_an_unsure_union_receiver_stays() {
    let bodies = [
        // Right use stays silent.
        "v = box.all(x); v = [v] unless x.is_a?(String); v.map { |one| one.chars.first }",
        // Misspelled call past the unsure union receiver (`Integer | Array[Integer]` lacks `chars`).
        "v = box.all(x); v = [v] unless x.is_a?(String); v.map { |one| one.chars.frist }",
        // Wrong argument past the unsure union receiver.
        "v = box.all(x); v = [v] unless x.is_a?(String); v.map { |one| box.some(one.size) }",
        // Direct read through `first` past the wrap.
        "v = box.all(x); v = [v] unless x.is_a?(String); one = v.first; return unless one; one.chars.frist",
    ];
    let Some(document) = check(
        "every-overload-wrap",
        &bodies,
        &["--every-overload", "--calls"],
    ) else {
        return;
    };
    assert_eq!(refused(&document), [1, 2, 3], "{document}");
    assert!(
        document.contains("Type `::Array[::String]` does not have method `frist`"),
        "{document}"
    );
    assert!(
        document
            .contains("Cannot pass a value of type `::Integer` as an argument of type `::String`"),
        "{document}"
    );
}

/// A block pass that is not a symbol stays refused, and a call that no overload
/// takes stays refused when an argument may be nil. A call that one overload
/// takes for nil stays silent. A symbol can forward the index to mark or
/// to the second overload of maybe, but not to id.
#[test]
fn a_sure_refusal_stays_when_a_block_or_a_nil_cannot_fit() {
    let dir = std::env::temp_dir().join(format!("scarp-every-sure-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    write(
        "Steepfile",
        "target :app do\n  check \"p.rb\"\n  signature \"p.rbs\"\nend\n",
    );
    write(
        "p.rbs",
        "class Pair\n  def mixed: (String, String) -> String | (nil, nil) -> nil\nend\nclass Box\n  def find: (untyped) -> (Order | Array[Order])\n  def pick: (untyped) -> Order | (untyped) -> Array[Order]\n  def many: (untyped) -> Array[Order] | (untyped) -> Order\nend\nclass Order\n  def id: () -> Integer\n  def mark: (Integer) -> Integer\n  def maybe: () -> Integer | (Integer) -> Integer\nend\nclass P\n  def number: (Integer? size) -> untyped\n  def one_pair: (String? text, String? other) -> untyped\n  def question: (String? text) -> untyped\n  def calls: (untyped ids) -> untyped\n  def picks: (untyped ids) -> untyped\n  def bad_pass: (untyped ids) -> untyped\nend\n",
    );
    write(
        "p.rb",
        "class P\n  def number(size)\n    1 + size\n  end\n\n  def one_pair(text, other)\n    Pair.new.mixed(text, other)\n  end\n\n  def question(text)\n    /a/.match?(text)\n  end\n\n  def calls(ids)\n    wanted = Box.new.find(ids)\n    wanted.map(&42)\n    wanted.map(&:nmae)\n    wanted.each_with_index(&:id)\n  end\n\n  def picks(ids)\n    wanted = Box.new.pick(ids)\n    wanted.each_with_index(&:id)\n    wanted.map(&:id)\n    wanted.each_with_index(&:mark)\n    wanted.each_with_index(&:maybe)\n    rows = Box.new.many(ids)\n    rows.map(&42)\n  end\n\n  def bad_pass(ids)\n    wanted = Box.new.pick(ids)\n    wanted.map(&42)\n  end\nend\n",
    );
    let run = |flags: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_scarp"))
            .args(["check", "--format=json"])
            .args(flags)
            .current_dir(&dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let plain = run(&[]);
    if plain.contains("is not installed") {
        eprintln!("skipped: {plain}");
        std::fs::remove_dir_all(&dir).unwrap();
        return;
    }
    let weighed = run(&["--every-overload"]);
    std::fs::remove_dir_all(&dir).unwrap();
    let lines = |document: &str| {
        let mut found: Vec<usize> = document
            .lines()
            .filter(|l| l.contains("{\"code\":\"Ruby::"))
            .filter_map(|l| {
                let line = l.split("\"start\":{\"line\":").nth(1)?;
                line.split(',').next()?.parse().ok()
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    };
    assert_eq!(
        lines(&plain),
        [3, 7, 11, 16, 17, 18, 23, 24, 25, 26, 28, 33],
        "{plain}"
    );
    assert_eq!(lines(&weighed), [3, 7, 16, 17, 18, 23, 28, 33], "{weighed}");
    // Choosing the array first must reject the block itself, not just
    // report a missing map on the other receiver.
    for document in [&plain, &weighed] {
        for (line, code) in [
            (3, "Ruby::UnresolvedOverloading"),
            (7, "Ruby::UnresolvedOverloading"),
            (28, "Ruby::BlockTypeMismatch"),
            // With Order first, the array alternative also rejects &42,
            // so the original missing map must survive the second reading.
            (33, "Ruby::NoMethod"),
        ] {
            let start = format!("\"start\":{{\"line\":{line},");
            let kind = format!("\"code\":\"{code}\"");
            assert!(
                document
                    .lines()
                    .any(|row| row.contains(&start) && row.contains(&kind)),
                "{document}"
            );
        }
    }
}

/// An unconditional break leaves no elements from the original array.
/// A conditional break can leave some, and the break value can itself
/// depend on the element that the chosen overload supplies.
#[test]
fn a_direct_break_gives_the_only_elements_of_the_filtered_list() {
    let bodies = [
        "Array(x).select { break [1] }.each { |n| n.upcase }",
        "Array(x).select { break ['a'] }.each { |s| s.upcase }",
        "Array(x).select { |s| break [s] }.each { |s| s.upcase }",
        "Array(x).select { break [1] if c; true }.each { |s| s.upcase }",
        "Array(x).select { break [1] }.each { |n| n.abs }",
        "Array(x).select { break [1] }.map(&:upcase)",
        "Array(x).filter { break [1] }.each { |n| n.upcase }",
        "Array(x).reject { break [1] }.each { |n| n.upcase }",
        "Array(x).take_while { break [1] }.each { |n| n.upcase }",
        "Array(x).drop_while { break [1] }.each { |n| n.upcase }",
    ];
    let Some(weighed) = check("direct-break", &bodies, &["--every-overload"]) else {
        return;
    };
    assert_eq!(refused(&weighed), [0, 5, 6, 7, 8, 9], "{weighed}");
    let messages = weighed.lines().filter(|line| {
        line.contains("Type `::Integer` does not have method `upcase`")
            && line.contains("Ruby::NoMethod")
    });
    assert_eq!(messages.count(), 5, "{weighed}");
}

/// Repeated calls in one literal share the choice of overload. One
/// incompatible use still rules the choice out, wherever it occurs.
#[test]
fn repeated_arguments_still_have_to_agree() {
    let many = ["box.at(x).upcase"; 100].join(", ");
    let same = format!("[{many}]");
    let last = format!("[{many}, box.at(x).abs]");
    let first = format!("[box.at(x).abs, {many}]");
    let bodies = [same.as_str(), last.as_str(), first.as_str()];
    let Some(plain) = check("repeated-off", &bodies, &[]) else {
        return;
    };
    assert_eq!(refused(&plain), [0, 1, 2]);
    let weighed = check("repeated-on", &bodies, &["--every-overload"]).unwrap();
    assert_eq!(refused(&weighed), [1, 2]);
}
