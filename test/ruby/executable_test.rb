# frozen_string_literal: true

# How exe/scarp finds the binary of a platform gem, and what it says when the gem has none.

require_relative "test_helper"

class ExecutableTest < Minitest::Test
  # A copy of the gem's lib/ and exe/scarp, so a test can put a binary in exe/<platform>/ or
  # leave it out without touching the checkout.
  def with_gem_copy
    Dir.mktmpdir do |dir|
      FileUtils.cp_r(File.join(ScarpTestSupport::ROOT, "lib"), dir)
      FileUtils.mkdir_p(File.join(dir, "exe"))
      FileUtils.cp(File.join(ScarpTestSupport::ROOT, "exe/scarp"), File.join(dir, "exe"))
      yield dir
    end
  end

  def run_exe(dir, *args, env: {})
    Open3.capture3({"SCARP_EXECUTABLE" => nil}.merge(env), RbConfig.ruby, "-I", File.join(dir, "lib"),
      File.join(dir, "exe/scarp"), *args, chdir: dir)
  end

  def test_the_ruby_platform_gem_says_it_has_no_binary
    with_gem_copy do |dir|
      _, err, status = run_exe(dir, "check")
      assert_equal 127, status.exitstatus
      assert_match(/Cannot find the scarp executable for #{Regexp.escape(Gem::Platform.local.to_s)}/, err)
      assert_match(/bundle lock --add-platform/, err)
    end
  end

  def test_the_binary_of_the_local_platform_runs_with_the_arguments
    binary = ScarpTestSupport.require_binary(self)
    platform = Scarp::NATIVE_PLATFORMS.find { Gem::Platform.match_gem?(Gem::Platform.new(_1), "scarp") }
    skip("no native platform matches #{Gem::Platform.local}") unless platform
    with_gem_copy do |dir|
      # A binary of another platform must not be picked.
      other = (Scarp::NATIVE_PLATFORMS - [platform]).first
      FileUtils.mkdir_p(File.join(dir, "exe", other))
      File.write(File.join(dir, "exe", other, "scarp"), "#!/bin/sh\nexit 99\n")
      File.chmod(0o755, File.join(dir, "exe", other, "scarp"))
      FileUtils.mkdir_p(File.join(dir, "exe", platform))
      FileUtils.cp(binary, File.join(dir, "exe", platform, "scarp"))

      _, err, status = run_exe(dir, "rbs-dump")
      assert_equal 0, status.exitstatus, err
      out, err, status = run_exe(dir, "no-such-command")
      assert_equal 2, status.exitstatus
      assert_match(/usage: scarp check/, err + out)
    end
  end

  def test_scarp_executable_names_the_binary
    ScarpTestSupport.with_binary(self) { |path| assert_equal path, Scarp.executable }
    saved = ENV["SCARP_EXECUTABLE"]
    ENV["SCARP_EXECUTABLE"] = File.join(ScarpTestSupport::ROOT, "no-such-scarp")
    assert_raises(Scarp::ExecutableNotFound) { Scarp.executable }
  ensure
    ENV["SCARP_EXECUTABLE"] = saved
  end

  def test_the_environment_names_what_this_ruby_sees
    env = Scarp.command_env
    assert_equal Gem.path.join(File::PATH_SEPARATOR), env["SCARP_GEM_PATH"] unless ENV["SCARP_GEM_PATH"]
    assert_equal RbConfig::CONFIG["ruby_version"], env["SCARP_RUBY_VERSION"] unless ENV["SCARP_GEM_PATH"]
    rbs = Gem::Specification.find_by_name("rbs", "4.2.0").full_gem_path
    assert_equal rbs, env["SCARP_RBS_DIR"] unless ENV["SCARP_RBS_DIR"]
  rescue Gem::MissingSpecError
    assert_nil env["SCARP_RBS_DIR"]
  end
end
