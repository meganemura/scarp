# frozen_string_literal: true

# Finds the scarp binary that a platform gem ships, and the environment that tells the binary
# what this Ruby knows. It does not run the binary.
module Scarp
  # The binaries of the platform gems live in exe/<platform>/scarp. The gem of the "ruby"
  # platform ships none.
  EXE_DIR = File.join(File.expand_path(File.dirname(__FILE__, 3)), "exe")

  # The platforms a gem with a binary is built for, by Gem::Platform name.
  NATIVE_PLATFORMS = %w[
    arm64-darwin
    x86_64-linux-gnu
    aarch64-linux-gnu
  ].freeze

  class Error < StandardError
  end

  # The binary is not in this gem: the gem of the "ruby" platform was installed, or the
  # platform has no build.
  class ExecutableNotFound < Error
  end

  class << self
    # The path of the scarp binary: SCARP_EXECUTABLE when it is set, otherwise the binary
    # this gem ships for the local platform.
    def executable
      given = ENV["SCARP_EXECUTABLE"]
      if given && !given.empty?
        return given if File.file?(given) && File.executable?(given)

        raise ExecutableNotFound, "SCARP_EXECUTABLE is set to #{given}, which is not an executable file"
      end

      found = Dir.glob(File.join(EXE_DIR, "*", "scarp")).find do |path|
        Gem::Platform.match_gem?(Gem::Platform.new(File.basename(File.dirname(path))), "scarp")
      end
      return found if found

      raise ExecutableNotFound, not_found_message
    end

    # Variables for the binary, so it reads library signatures from the gems this Ruby sees
    # instead of starting a Ruby of its own to ask. Under `bundle exec` this Ruby sees the
    # bundle, as Steep does. A variable that is already set is left to the caller.
    def command_env
      env = {} #: Hash[String, String]
      # The binary resolves the checked project's lockfile after changing
      # directory. The gem dependency is a fallback, never a user override.
      unless ENV["SCARP_RBS_DIR"] || ENV["SCARP_DEFAULT_RBS_DIR"]
        rbs = rbs_dir
        env["SCARP_DEFAULT_RBS_DIR"] = rbs if rbs
      end
      unless ENV["SCARP_GEM_PATH"]
        env["SCARP_GEM_PATH"] = Gem.path.join(File::PATH_SEPARATOR)
        # With the version, the binary adds a bundle's own directory (`bundle config set
        # path`) to Gem.path, as it does with the paths it asks a Ruby for.
        env["SCARP_RUBY_VERSION"] = RbConfig::CONFIG["ruby_version"]
      end
      env
    end

    private

    # The supported reference versions for a project without a locked rbs.
    def rbs_dir
      %w[4.3.0 4.4.0 4.2.0].each do |version|
        return Gem::Specification.find_by_name("rbs", version).full_gem_path
      rescue Gem::MissingSpecError
        next
      end
      nil
    end

    def local_platform
      Gem::Platform.local.to_s
    end

    def not_found_message
      <<~MESSAGE
        Cannot find the scarp executable for #{local_platform} in #{EXE_DIR}.

        scarp ships a prebuilt binary in a gem for each of these platforms:
        #{NATIVE_PLATFORMS.join(", ")}.
        This copy of the gem has none, so either it is the gem of the "ruby"
        platform, or the platform has no build.

        Under Bundler, make sure the lockfile lists this platform:

            bundle lock --add-platform #{local_platform}
            bundle install

        and that `bundle config force_ruby_platform` is not true.

        To use a scarp built from source, set SCARP_EXECUTABLE to its path.
      MESSAGE
    end
  end
end
