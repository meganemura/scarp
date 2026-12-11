# Prints the severity Steep reports each Ruby diagnostic at for every target of each Steepfile,
# and which `steep check --severity-level` values keep it, in the form
# `tests/steep_levels_parity.rs` prints scarp's answers.
#
#   bundle exec ruby test/support/steep_levels.rb STEEPFILE...
#
# Each line, for a target and then each of its groups (`<target>.<group>`):
# `<steepfile> <target> <diagnostic> <severity|hidden> <kept levels>`. The severity
# comes from `Diagnostic::LSPFormatter#severity_for` over the target's
# `code_diagnostics_config`, the kept levels from `DriverHelper#keep_diagnostic?`.

require "steep"

helper = Object.new.extend(Steep::Drivers::Utils::DriverHelper)
names = { 1 => "error", 2 => "warning", 3 => "information", 4 => "hint" }
levels = [:hint, :information, :warning, :error]

ARGV.each do |file|
  path = Pathname(file).realpath
  project = Steep::Project.new(steepfile_path: path)
  Steep::Project::DSL.parse(project, path.read, filename: path.to_s)
  project.targets.each do |target|
    [[target.name.to_s, target], *target.groups.map { ["#{target.name}.#{_1.name}", _1] }].each do |label, group|
      formatter = Steep::Diagnostic::LSPFormatter.new(group.code_diagnostics_config)
      Steep::Diagnostic::Ruby::ALL.sort_by(&:name).each do |klass|
        severity = formatter.severity_for(klass.allocate)
        kept =
          if severity
            levels.select { helper.keep_diagnostic?({ severity: severity }, severity_level: _1) }.join(",")
          else
            "-"
          end
        puts "#{file} #{label} #{klass.name.split("::").last} #{severity ? names.fetch(severity) : "hidden"} #{kept}"
      end
    end
  end
end
