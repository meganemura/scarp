# Runs Steep and scarp on the same projects and counts how many of Steep's diagnostics scarp
# reports exactly: same file, range, severity, code, and message.
#
#   ruby test/compat/run.rb [--scarp PATH] [--refresh] [--show] [PROJECT_DIR ...]
#
# Without project directories it runs every smoke project of Steep v2.1.0 (test/support/fetch-corpora).
# Each project is copied to tmp/compat/work, so neither tool writes into the original. Steep's
# result is kept in tmp/compat/steep and reused until --refresh.

require "fileutils"
require "json"
require "open3"
require "yaml"

ROOT = File.expand_path("../..", __dir__)
TMP = File.join(ROOT, "tmp/compat")

options = { scarp: File.join(ROOT, "target/release/scarp"), refresh: false, show: false }
dirs = []
args = ARGV.dup
until args.empty?
  arg = args.shift
  case arg
  when "--scarp" then options[:scarp] = File.expand_path(args.shift)
  when "--refresh" then options[:refresh] = true
  when "--show" then options[:show] = true
  else dirs << File.expand_path(arg)
  end
end
if dirs.empty?
  smoke = File.join(ROOT, "tmp/steep/smoke")
  abort "no projects: run test/support/fetch-corpora first" unless Dir.exist?(smoke)
  dirs = Dir.children(smoke).sort.map { File.join(smoke, _1) }.select { File.file?(File.join(_1, "Steepfile")) }
end

def diagnostics_of(path)
  return [] unless File.file?(path)
  (YAML.load_file(path) || []).flat_map do |entry|
    entry.fetch("diagnostics").map do |d|
      r = d.fetch("range")
      [entry.fetch("file"), r["start"]["line"], r["start"]["character"], r["end"]["line"], r["end"]["character"],
       d.fetch("severity"), d.fetch("code"), d.fetch("message")]
    end
  end
end

def run_in(dir, env, *command)
  out, status = Open3.capture2e(env, *command, chdir: dir)
  [out, status]
end

# Each project gets a name that stays the same between runs: its directory and its parent.
def name_of(dir)
  File.join(File.basename(File.dirname(dir)), File.basename(dir))
end

env = { "BUNDLE_GEMFILE" => File.join(ROOT, "Gemfile"), "LANG" => "C.UTF-8" }
total = { steep: 0, matched: 0, extra: 0 }
missing_codes = Hash.new(0)
extra_codes = Hash.new(0)
rows = []

dirs.each do |dir|
  name = name_of(dir)
  work = File.join(TMP, "work", name)
  steep_yml = File.join(TMP, "steep", "#{name}.yml")
  scarp_yml = File.join(TMP, "scarp", "#{name}.yml")
  FileUtils.rm_rf(work)
  FileUtils.mkdir_p(File.dirname(work))
  FileUtils.cp_r(dir, work)
  FileUtils.mkdir_p(File.dirname(steep_yml))
  FileUtils.mkdir_p(File.dirname(scarp_yml))

  if options[:refresh] || !File.file?(steep_yml)
    FileUtils.rm_f(steep_yml)
    out, status = run_in(work, env, "bundle", "exec", "steep", "check", "--save-expectations=#{steep_yml}")
    abort "steep failed on #{name}:\n#{out}" unless File.file?(steep_yml) || status.success?
  end

  FileUtils.rm_f(scarp_yml)
  out, status = run_in(work, {}, options[:scarp], "check", "--save-expectations=#{scarp_yml}")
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
  rows << [name, matched, expected.size, remaining.size, failure]

  if options[:show] && (!missing.empty? || !remaining.empty?)
    puts "== #{name}"
    missing.each { puts "- #{_1.inspect}" }
    remaining.each { puts "+ #{_1.inspect}" }
  end
end

rows.each do |name, matched, expected, extra, failure|
  line = format("%-40s %4d / %-4d extra %d", name, matched, expected, extra)
  line += "  scarp failed: #{failure}" if failure
  puts line
end
puts
puts "projects #{rows.size}, matched #{total[:matched]} / #{total[:steep]}, extra #{total[:extra]}"
puts "missing by code: #{missing_codes.sort_by { -_2 }.map { "#{_1} #{_2}" }.join(", ")}" unless missing_codes.empty?
puts "extra by code: #{extra_codes.sort_by { -_2 }.map { "#{_1} #{_2}" }.join(", ")}" unless extra_codes.empty?
File.write(File.join(TMP, "summary.json"), JSON.pretty_generate(total.merge(projects: rows.size)))
