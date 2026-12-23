# Runs Steep and scarp on the same projects and counts how many of Steep's diagnostics scarp
# reports exactly: same file, range, severity, code, and message.
#
#   ruby test/compat/run.rb [--scarp PATH] [--refresh] [--show] [--severity-level LEVEL]
#                           [--real] [--project PATH]... [PROJECT_DIR ...]
#
# Without projects it runs every smoke project of Steep v2.2.0 (test/support/fetch-corpora).
# `--real` runs the real projects of test/compat/real.yml instead: projects run as they are,
# with their own Steepfile, bundle, and rbs collection. `--project PATH` adds a local real
# project that is not committed; it is measured the same way.
#
# Each project is copied to tmp/compat/work, so neither tool writes into the original. A real
# project's copy gets `bundle install` when its bundle is not complete, and
# `rbs collection install --frozen` for each collection it has a lockfile of. Both tools run in
# the copy with the same environment: BUNDLE_GEMFILE names the project's Gemfile, or scarp's
# when the project has none (or the corpus entry says so). Steep's result is kept in
# tmp/compat/steep, by the versions of Steep and rbs in scarp's bundle, and reused until
# --refresh; the time of a reused run is not measured again.
#
# Both tools run one job. With more, Steep hands a file to whichever worker is free, and the
# numbers in type variables such as `T(12)` differ from one run of Steep to the next.
# SCARP_COMPAT_TMP moves tmp/compat, so two checkouts can measure at once.

require "fileutils"
require "json"
require "open3"
require "yaml"

ROOT = File.expand_path("../..", __dir__)
TMP = ENV.fetch("SCARP_COMPAT_TMP") { File.join(ROOT, "tmp/compat") }
# SCARP_COMPAT_GEMFILE measures with another pair of Steep and rbs.
SCARP_GEMFILE = ENV.fetch("SCARP_COMPAT_GEMFILE") { File.join(ROOT, "Gemfile") }
REFERENCE = File.read("#{SCARP_GEMFILE}.lock").scan(/^    ((?:steep|rbs) \(.+\))$/).join("-").delete("()").tr(" ", "-")

options = { scarp: File.join(ROOT, "target/release/scarp"), refresh: false, show: false, real: false, severity: nil }
dirs = []
locals = []
args = ARGV.dup
until args.empty?
  arg = args.shift
  case arg
  when "--scarp" then options[:scarp] = File.expand_path(args.shift)
  when "--refresh" then options[:refresh] = true
  when "--show" then options[:show] = true
  when "--real" then options[:real] = true
  when "--severity-level" then options[:severity] = args.shift
  when "--project" then locals << File.expand_path(args.shift)
  else dirs << File.expand_path(arg)
  end
end

# A project to measure: where it is, the name its results are kept under, and how it runs.
Project = Struct.new(:dir, :name, :real, :gemfile, :exclude, keyword_init: true)

projects = dirs.map { Project.new(dir: _1, name: File.join(File.basename(File.dirname(_1)), File.basename(_1)), real: false) }
if options[:real]
  YAML.load_file(File.join(__dir__, "real.yml")).each do |entry|
    dir = File.join(ROOT, entry.fetch("path"))
    abort "missing #{dir}: run test/support/fetch-corpora first" unless Dir.exist?(dir)
    projects << Project.new(dir: dir, name: File.join("real", entry.fetch("name")), real: true,
                            gemfile: entry["gemfile"] == "scarp" ? SCARP_GEMFILE : nil,
                            exclude: entry.fetch("exclude", []))
  end
end
locals.each do |dir|
  abort "no Steepfile in #{dir}" unless File.file?(File.join(dir, "Steepfile"))
  projects << Project.new(dir: dir, name: File.join("local", File.basename(dir)), real: true, exclude: [])
end
if projects.empty?
  smoke = File.join(ROOT, "tmp/steep/smoke")
  abort "no projects: run test/support/fetch-corpora first" unless Dir.exist?(smoke)
  projects = Dir.children(smoke).sort.map { File.join(smoke, _1) }.select { File.file?(File.join(_1, "Steepfile")) }
    .map { Project.new(dir: _1, name: File.join("smoke", File.basename(_1)), real: false) }
end

# `Ruby::UnexpectedError` carries the Ruby backtrace of the exception Steep rescued, which names
# Steep's own files and lines; scarp has no Ruby stack to print, so only the first line (the
# exception and its message) is compared.
def comparable_message(code, message)
  code == "Ruby::UnexpectedError" ? message.lines.first.chomp : message
end

def diagnostics_of(path)
  return [] unless File.file?(path)
  (YAML.load_file(path) || []).flat_map do |entry|
    entry.fetch("diagnostics").map do |d|
      r = d.fetch("range")
      [entry.fetch("file"), r["start"]["line"], r["start"]["character"], r["end"]["line"], r["end"]["character"],
       d.fetch("severity"), d.fetch("code"), comparable_message(d.fetch("code"), d.fetch("message"))]
    end
  end
end

def run_in(dir, env, *command)
  started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
  out, status = Open3.capture2e(env, *command, chdir: dir)
  [out, status, Process.clock_gettime(Process::CLOCK_MONOTONIC) - started]
end

# A copy without version control, so a project's history does not slow the copy down.
def copy_project(project, work)
  FileUtils.rm_rf(work)
  FileUtils.mkdir_p(work)
  Dir.children(project.dir).each do |child|
    next if child == ".git" || (project.exclude || []).include?(child)
    FileUtils.cp_r(File.join(project.dir, child), work)
  end
end

# The bundle and the collections a real project needs, prepared in its copy.
def prepare(project, work, env)
  out, status, = run_in(work, env, "bundle", "check")
  unless status.success?
    out, status, = run_in(work, env, "bundle", "install")
    abort "bundle install failed in #{project.name}:\n#{out}" unless status.success?
  end
  Dir.glob("rbs_collection*.yaml", base: work).reject { _1.include?(".lock.") }.each do |config|
    lock = config.sub(/\.yaml\z/, ".lock.yaml")
    next unless File.file?(File.join(work, lock))
    out, status, = run_in(work, env, "bundle", "exec", "rbs", "--collection", config, "collection", "install", "--frozen")
    abort "rbs collection install failed in #{project.name}:\n#{out}" unless status.success?
  end
end

severity = options[:severity] ? ["--severity-level=#{options[:severity]}"] : []
suffix = options[:severity] ? "-#{options[:severity]}" : ""
total = { steep: 0, matched: 0, extra: 0 }
missing_codes = Hash.new(0)
extra_codes = Hash.new(0)
rows = []

projects.each do |project|
  name = project.name
  work = File.join(TMP, "work", name)
  steep_yml = File.join(TMP, "steep", REFERENCE, "#{name}#{suffix}.yml")
  scarp_yml = File.join(TMP, "scarp", "#{name}#{suffix}.yml")
  copy_project(project, work)
  FileUtils.mkdir_p(File.dirname(steep_yml))
  FileUtils.mkdir_p(File.dirname(scarp_yml))

  gemfile = project.gemfile || (project.real && File.file?(File.join(work, "Gemfile")) ? File.join(work, "Gemfile") : SCARP_GEMFILE)
  env = { "BUNDLE_GEMFILE" => gemfile, "LANG" => "C.UTF-8" }
  prepare(project, work, env) if project.real

  steep_time = nil
  if options[:refresh] || !File.file?(steep_yml)
    FileUtils.rm_f(steep_yml)
    out, status, steep_time = run_in(work, env, "bundle", "exec", "steep", "check", "--jobs=1", *severity, "--save-expectations=#{steep_yml}")
    abort "steep failed on #{name}:\n#{out}" unless File.file?(steep_yml) || status.success?
  end

  FileUtils.rm_f(scarp_yml)
  out, status, scarp_time = run_in(work, env, options[:scarp], "check", "--jobs=1", *severity, "--save-expectations=#{scarp_yml}")
  failure = status.exitstatus == 2 ? out.lines.first&.strip : nil

  expected = diagnostics_of(steep_yml)
  actual = diagnostics_of(scarp_yml)
  remaining = actual.dup
  matched = expected.count { |d| (i = remaining.index(d)) && remaining.delete_at(i) }
  missing = expected.dup
  actual.each { |d| (i = missing.index(d)) && missing.delete_at(i) }

  missing.each { missing_codes[_1[6]] += 1 }
  remaining.each { extra_codes[_1[6]] += 1 }
  total[:steep] += expected.size
  total[:matched] += matched
  total[:extra] += remaining.size
  rows << [name, matched, expected.size, remaining.size, failure, steep_time, scarp_time]

  if options[:show] && (!missing.empty? || !remaining.empty?)
    puts "== #{name}"
    missing.each { puts "- #{_1.inspect}" }
    remaining.each { puts "+ #{_1.inspect}" }
  end
end

rows.each do |name, matched, expected, extra, failure, steep_time, scarp_time|
  line = format("%-40s %4d / %-4d extra %d", name, matched, expected, extra)
  line += format("  steep %.1fs", steep_time) if steep_time
  line += format("  scarp %.1fs", scarp_time) if projects.any?(&:real)
  line += "  scarp failed: #{failure}" if failure
  puts line
end
puts
puts "projects #{rows.size}, matched #{total[:matched]} / #{total[:steep]}, extra #{total[:extra]}"
puts "missing by code: #{missing_codes.sort_by { -_2 }.map { "#{_1} #{_2}" }.join(", ")}" unless missing_codes.empty?
puts "extra by code: #{extra_codes.sort_by { -_2 }.map { "#{_1} #{_2}" }.join(", ")}" unless extra_codes.empty?
File.write(File.join(TMP, "summary#{suffix}.json"), JSON.pretty_generate(total.merge(projects: rows.size)))
