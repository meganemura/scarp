# Runs one checker on copies of Steep projects and prints each diagnostic it saves as one line,
# sorted, so a test can compare the two checkers line by line.
#
#   ruby test/support/signature_expectations.rb steep DIR...
#   ruby test/support/signature_expectations.rb PATH_TO_SCARP DIR...
#
# Both checkers read the same YAML here, so the comparison does not depend on how each one
# folds long lines. Each project is copied first because Steep writes into its directory.

require "fileutils"
require "open3"
require "tmpdir"
require "yaml"

tool, *dirs = ARGV
abort "usage: #{$0} steep|SCARP DIR..." if tool.nil? || dirs.empty?

env = { "LANG" => "C.UTF-8" }
command = tool == "steep" ? %w[bundle exec steep check] : [File.expand_path(tool), "check"]
env["BUNDLE_GEMFILE"] = File.expand_path("../../Gemfile", __dir__) if tool == "steep"

dirs.each do |dir|
  name = File.basename(dir)
  Dir.mktmpdir("signature-expectations") do |tmp|
    work = File.join(tmp, name)
    FileUtils.cp_r(dir, work)
    out_file = File.join(tmp, "out.yml")
    out, = Open3.capture2e(env, *command, "--save-expectations=#{out_file}", chdir: work)
    abort "#{tool} saved nothing for #{name}:\n#{out}" unless File.file?(out_file)
    lines = (YAML.load_file(out_file) || []).flat_map do |entry|
      entry.fetch("diagnostics").map do |d|
        s, e = d.fetch("range").values_at("start", "end")
        [name, entry.fetch("file"), "#{s["line"]}:#{s["character"]}-#{e["line"]}:#{e["character"]}",
         d.fetch("severity"), d.fetch("code"), d.fetch("message").inspect].join("\t")
      end
    end
    puts lines.sort
  end
end
