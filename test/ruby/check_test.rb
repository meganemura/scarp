# frozen_string_literal: true

# Scarp.check runs the real binary on test/fixtures/json_output and must give back every field
# of the document the binary writes, read here a second time with JSON alone.

require_relative "test_helper"

class CheckTest < Minitest::Test
  FIXTURE = File.join(ScarpTestSupport::ROOT, "test/fixtures/json_output")

  def setup
    @binary = ScarpTestSupport.require_binary(self)
  end

  def check(**options)
    ScarpTestSupport.with_binary(self) { Scarp.check(dir: FIXTURE, **options) }
  end

  # The document as the binary writes it, with the environment the API passes.
  def document(*args)
    out, err, status = Open3.capture3(Scarp.command_env, @binary, "check", "--format=json", *args,
      chdir: FIXTURE)
    assert_includes [0, 1], status.exitstatus, err
    [JSON.parse(out), status.exitstatus]
  end

  # assert_equal that also takes nil, which the document gives for many fields.
  def assert_value(expected, actual, message = nil)
    expected.nil? ? assert_nil(actual, message) : assert_equal(expected, actual, message)
  end

  def position(json)
    json && Scarp::Position.new(line: json["line"], column: json["column"])
  end

  def assert_range(json, value)
    assert_value position(json["start"]), value.start
    assert_value position(json["end"]), value.end
  end

  def assert_arguments(json, arguments)
    assert_value json&.map { [_1["node"], _1["type"], _1["entries"]] },
      arguments&.map { [_1.node, _1.type, _1.entries] }
  end

  def assert_block_pass(json, value)
    if json.key?("block_pass")
      assert_value json["block_pass"], value.block_pass.type
    else
      assert_nil value.block_pass
    end
  end

  def test_every_field_of_the_document_with_calls
    json, status = document("--calls", "--severity-level=hint")
    result = check(calls: true, severity_level: "hint")

    assert_value 1, result.version
    assert_value status, result.status
    assert_value json["files"].size, result.files.size
    json["files"].zip(result.files) do |jf, file|
      assert_value jf["path"], file.path
      assert_value jf["kind"], file.kind
      assert_value jf["status"], file.status
      assert_value jf["stats"], file.stats&.to_h&.transform_keys(&:to_s)
      assert_value jf["unchecked"]&.size, file.unchecked&.size
      jf["unchecked"]&.zip(file.unchecked || []) do |ju, unchecked|
        assert_value ju["reason"], unchecked.reason
        assert_value ju["message"], unchecked.message
        assert_range ju, unchecked
      end
      assert_value jf["diagnostics"].size, file.diagnostics.size
      jf["diagnostics"].zip(file.diagnostics) { |jd, d| assert_diagnostic(jd, d) }
      assert_value jf["calls"]&.size, file.calls&.size
      jf["calls"]&.zip(file.calls || []) { |jc, c| assert_call(jc, c) }
    end

    assert_value json["targets"].size, result.targets.size
    json["targets"].zip(result.targets) do |jt, target|
      assert_value jt["name"], target.name
      assert_value jt["source_files"], target.source_files
      assert_value jt["signature_files"], target.signature_files
      assert_value jt["libraries"], target.libraries.map { _1.to_h.transform_keys(&:to_s) }
      assert_value jt["library_error"], target.library_error
      assert_value jt["collection"], target.collection&.to_h&.transform_keys(&:to_s)
    end
  end

  def assert_diagnostic(json, d)
    %w[code severity header message].each { assert_value json[_1], d.public_send(_1) }
    assert_range json, d
    assert_value json["context"], d.context&.to_h&.transform_keys(&:to_s)
    if (jc = json["call"])
      %w[method_name receiver_type return_type self_type keywords keyword_splats].each do
        assert_value jc[_1], d.call.public_send(_1)
      end
      assert_range jc, d.call
      assert_arguments jc["arguments"], d.call.arguments
      assert_block_pass jc, d.call
    else
      assert_nil d.call
    end
    if (je = json["enclosing_call"])
      %w[method_name keywords keyword_splats].each { assert_value je[_1], d.enclosing_call.public_send(_1) }
      assert_range je, d.enclosing_call
      assert_arguments je["arguments"], d.enclosing_call.arguments
      assert_block_pass je, d.enclosing_call
    else
      assert_nil d.enclosing_call
    end
  end

  def assert_call(json, c)
    %w[method_name node kind receiver_type return_type keywords keyword_splats method_decls self_type].each do
      assert_value json[_1], c.public_send(_1)
    end
    assert_value json.fetch("built", false), c.built
    assert_range json, c
    assert_value json["receiver"], c.receiver&.to_h&.transform_keys(&:to_s)
    assert_arguments json["arguments"], c.arguments
    assert_block_pass json, c
    assert_value json["receiver_chain"]&.size, c.receiver_chain&.size
    json["receiver_chain"]&.zip(c.receiver_chain || []) do |jl, link|
      assert_value jl["node"], link.node
      assert_value jl["type"], link.type
      assert_range jl, link
      assert_value jl.key?("context"), link.root
      assert_value jl["in_type_env"], link.in_type_env
      jx = jl["context"]
      if jx
        %w[self_type class_name method_name].each { assert_value jx[_1], link.context.public_send(_1) }
        assert_value jx["method_signature"], link.context.method_signature&.to_h&.transform_keys(&:to_s)
      else
        assert_nil link.context
      end
    end
  end

  def test_what_a_tool_reads_from_the_fixture
    result = check(calls: true)

    assert_value 1, result.status
    refute result.success?
    user = result.files.find { _1.path == "app/user.rb" }
    no_method = user.diagnostics.find { _1.code == "Ruby::NoMethod" }
    assert_value "order", no_method.call.method_name
    assert_value "singleton(::User)", no_method.call.self_type
    assert_value Scarp::Position.new(line: 3, column: 24), no_method.start

    chain = result.files.find { _1.path == "app/chain.rb" }
    assert_value chain.calls.count(&:untyped?), chain.stats.untyped_calls
    root = chain.calls.first.receiver_chain.find(&:root)
    assert_value "recent", root.context.method_name
    assert_value ["sig/invalid.rbs"], root.context.method_signature.files

    assert(result.files.select(&:signature?).all? { _1.calls.nil? && _1.status.nil? })
    assert_value "app", result.targets.first.name
    assert_value "core", result.targets.first.libraries.first.name
  end

  # docs/json-output.md: the calls of each kind are what `steep stats` counts.
  def test_the_calls_of_each_kind_add_up_to_the_stats
    check(calls: true).files.select(&:stats).each do |file|
      kinds = file.calls.map(&:kind).tally
      assert_value file.stats.typed_calls, kinds.fetch("typed", 0), file.path
      assert_value file.stats.untyped_calls, kinds.fetch("untyped", 0), file.path
      assert_value file.stats.error_calls, kinds.fetch("error", 0) + kinds.fetch("no_method", 0), file.path
    end
  end

  def test_calls_are_left_out_unless_asked_for
    result = check
    assert(result.files.select(&:ruby?).all? { _1.calls.nil? })
  end

  def test_the_severity_level_decides_which_diagnostics_are_kept
    hint = check(severity_level: :hint).diagnostics.size
    error = check(severity_level: "error").diagnostics.size
    assert_operator hint, :>=, error
    assert_raises(ArgumentError) { check(severity_level: "loud") }
  end

  def test_jobs_accepts_an_integer_string_and_rejects_invalid_text_before_launch
    assert_equal check(jobs: 2), check(jobs: "2")
    assert_raises(ArgumentError) { check(jobs: "oops") }
  end

  def test_the_gem_signature_accepts_the_jobs_values_of_the_ruby_api
    Dir.mktmpdir do |dir|
      FileUtils.mkdir_p(File.join(dir, "lib"))
      FileUtils.mkdir_p(File.join(dir, "sig"))
      File.write(File.join(dir, "Steepfile"), "target :app do\n  check \"lib\"\n  signature \"sig\"\nend\n")
      FileUtils.cp(File.join(ScarpTestSupport::ROOT, "sig/scarp.rbs"), File.join(dir, "sig"))
      File.write(File.join(dir, "lib/client.rb"), <<~RUBY)
        Scarp.check(jobs: 2)
        Scarp.check(jobs: "2")
        Scarp.check(jobs: nil)
      RUBY
      result = ScarpTestSupport.with_binary(self) { Scarp.check(dir: dir) }
      assert_empty result.diagnostics
    end
  end

  def test_a_check_that_cannot_run_raises_with_what_scarp_printed
    Dir.mktmpdir do |dir|
      File.write(File.join(dir, "Steepfile"), "target :app do\n  check \"app\"\nend\nsystem(\"true\")\n")
      error = assert_raises(Scarp::CheckFailed) do
        ScarpTestSupport.with_binary(self) { Scarp.check(dir: dir) }
      end
      assert_value 2, error.status
      refute_empty error.message
    end
  end

  def test_a_clean_project_succeeds
    Dir.mktmpdir do |dir|
      FileUtils.mkdir_p(File.join(dir, "lib"))
      FileUtils.mkdir_p(File.join(dir, "sig"))
      File.write(File.join(dir, "Steepfile"), "target :lib do\n  check \"lib\"\n  signature \"sig\"\nend\n")
      File.write(File.join(dir, "lib/greeter.rb"), "class Greeter\n  def greet(name) = \"Hello, \#{name}\"\nend\n")
      File.write(File.join(dir, "sig/greeter.rbs"), "class Greeter\n  def greet: (String) -> String\nend\n")
      result = ScarpTestSupport.with_binary(self) { Scarp.check(dir: dir) }
      assert result.success?
      assert_empty result.diagnostics
      assert_value ["lib/greeter.rb", "sig/greeter.rbs"], result.files.map(&:path)
    end
  end

  def test_a_document_of_another_version_is_refused
    error = assert_raises(Scarp::Error) { Scarp::Result.from_json({"version" => 2, "files" => [], "targets" => []}) }
    assert_match(/version 2/, error.message)
  end
end
