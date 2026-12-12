# frozen_string_literal: true

require_relative "lib/scarp/version"

# This builds the gem of the "ruby" platform, which ships no binary and says so when run.
# script/build-platform-gem builds the gem of each native platform from this spec, with the
# binary of that platform in exe/<platform>/scarp.
Gem::Specification.new do |spec|
  spec.name = "scarp"
  spec.version = Scarp::VERSION
  spec.authors = ["meganemura"]
  spec.summary = "Experimental: a Ruby type checker in Rust that reports what Steep 2.1.0 reports."
  spec.description = "An experiment, not ready for real use. Scarp reads a Steepfile and RBS signatures and reports the same diagnostics as `steep check`. " \
    "The gem ships the prebuilt scarp binary for each platform and a Ruby API that runs `scarp check --format=json`."
  spec.license = "MIT"
  spec.homepage = "https://github.com/meganemura/scarp"
  spec.metadata = {
    "source_code_uri" => spec.homepage,
    "changelog_uri" => "#{spec.homepage}/blob/main/CHANGELOG.md",
    "bug_tracker_uri" => "#{spec.homepage}/issues",
    "rubygems_mfa_required" => "true"
  }
  # Data, which the Ruby API's values are built on, arrived in Ruby 3.2; 3.3 is the oldest
  # Ruby the API is tested on.
  spec.required_ruby_version = ">= 3.3.0"
  # The platform gems name the libc (x86_64-linux-gnu, x86_64-linux-musl); RubyGems matches
  # such a platform to the local one from 3.3.22 on.
  spec.required_rubygems_version = ">= 3.3.22"
  spec.files = Dir["lib/**/*.rb", "sig/**/*.rbs", "exe/scarp", "README.md", "README.ja.md", "LICENSE", "NOTICE.md",
    "CHANGELOG.md"]
  # The binary reads the core and stdlib signatures of this rbs, the one Steep 2.1.0 uses.
  spec.add_dependency "rbs", "= 4.2.0"
  spec.bindir = "exe"
  spec.executables = ["scarp"]
end
