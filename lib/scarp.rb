# frozen_string_literal: true

# The Ruby side of scarp: it finds the binary a platform gem ships, runs
# `scarp check --format=json`, and returns the document as Ruby values. Parsing, type checking,
# and diagnostics stay in the binary; this layer knows only the command line and the JSON
# document of docs/json-output.md.

require "json"
require "open3"
require "tempfile"
require_relative "scarp/version"
require_relative "scarp/executable"
require_relative "scarp/result"

module Scarp
  # The check could not run (exit status 2): the Steepfile, the signatures' libraries, or the
  # binary itself failed. The message is what scarp printed on standard error.
  class CheckFailed < Error
    attr_reader :status

    def initialize(message, status)
      super(message)
      @status = status
    end
  end

  SEVERITY_LEVELS = %w[error warning information hint].freeze

  class << self
    # Runs `scarp check --format=json` and returns the document as a Result.
    #
    # dir: the directory scarp runs in. The Steepfile is read from it, and the bundle that
    #   decides which gems' signatures load is found from it, as for `steep check`.
    # steepfile: the Steepfile, relative to dir. Paths in the result are relative to the
    #   Steepfile's directory.
    # severity_level: which diagnostics are kept, "warning" by default.
    # calls: also every call of every Ruby file (Call), which is large on a real application.
    # jobs: the number of workers whose fresh type variable numbering scarp reproduces.
    #   An integer or a string accepted by Integer(). Nil uses the default.
    def check(dir: Dir.pwd, steepfile: nil, severity_level: nil, calls: false, jobs: nil)
      args = ["check", "--format=json"]
      args << "--steepfile=#{steepfile}" if steepfile
      if severity_level
        unless SEVERITY_LEVELS.include?(severity_level.to_s)
          raise ArgumentError, "severity_level must be one of #{SEVERITY_LEVELS.join(", ")}"
        end

        args << "--severity-level=#{severity_level}"
      end
      args << "--calls" if calls
      args << "--jobs=#{Integer(jobs)}" if jobs

      # The document goes to a file rather than a pipe: with calls it reaches tens of
      # megabytes, and a file needs no reader running while scarp writes.
      Tempfile.create(["scarp", ".json"]) do |output|
        output.close
        _, err, status = Open3.capture3(command_env, executable, *args, "--output=#{output.path}",
          chdir: dir.to_s)
        code = status.exitstatus
        unless code == 0 || code == 1
          raise CheckFailed.new(err.empty? ? "scarp check failed (#{status})" : err.chomp, code)
        end

        Result.from_json(JSON.parse(File.read(output.path, encoding: Encoding::UTF_8)), status: code)
      end
    end
  end
end
