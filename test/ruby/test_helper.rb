# frozen_string_literal: true

# Loads the gem's Ruby layer from this checkout and finds a scarp binary for the tests that run
# one: SCARP_EXECUTABLE, or the one cargo built here.

$LOAD_PATH.unshift(File.expand_path("../../lib", __dir__))
require "scarp"
require "minitest/autorun"
require "tmpdir"
require "fileutils"
require "json"
require "open3"
require "rbconfig"

module ScarpTestSupport
  ROOT = File.expand_path("../..", __dir__)

  module_function

  def binary
    given = ENV["SCARP_EXECUTABLE"]
    return given if given && !given.empty?

    %w[release debug].map { File.join(ROOT, "target", _1, "scarp") }.find { File.executable?(_1) }
  end

  def require_binary(test)
    path = binary
    test.skip("no scarp binary: run `cargo build --release` or set SCARP_EXECUTABLE") unless path
    path
  end

  # Runs the block with SCARP_EXECUTABLE set to the binary, so the API under test runs it.
  def with_binary(test)
    path = require_binary(test)
    saved = ENV["SCARP_EXECUTABLE"]
    ENV["SCARP_EXECUTABLE"] = path
    yield path
  ensure
    ENV["SCARP_EXECUTABLE"] = saved
  end
end
