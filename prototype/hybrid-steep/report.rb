# Prints the files profile.rb wrote into one directory as a table: per process, each
# category's exclusive CPU seconds and share of that process's CPU, the inclusive seconds of
# the outermost entries, and the call count, then the marks on the wall clock.
#
#   ruby report.rb DIR
require "json"

Dir.glob(File.join(ARGV.fetch(0), "*.json")).sort.each do |path|
  d = JSON.parse(File.read(path))
  base = d["role"] == "worker" ? d["cpu_at_fork"] : 0.0
  cpu = d["process_cpu"] - base
  rows = d["excl"].to_a
  untracked = cpu - rows.sum { _2 }
  if d["role"] == "master"
    rows << ["boot to preload (ruby, rubygems, bundle exec)", d["cpu_at_preload"]]
    untracked -= d["cpu_at_preload"]
  end
  rows << ["untracked", untracked]
  puts "== #{d["role"]} #{d["pid"]}: process CPU #{format("%.2f", cpu)} s#{d["role"] == "worker" ? " since fork" : ""}"
  puts format("   wall before preload (shell to -r): %.2f s", d["wall_before_preload"]) if d["wall_before_preload"]
  rows.sort_by { -_2 }.each do |name, t|
    incl = d["incl"][name]
    first = d.fetch("first", {})[name]
    last = d.fetch("last", {})[name]
    span = first ? format("wall %6.2f..%6.2f", first, last || first) : ""
    puts format("  %-48s %8.2f s %5.1f%%  incl %8s  calls %9s  %s", name, t, 100 * t / cpu, incl ? format("%.2f", incl) : "-", d["count"][name] || "-", span)
  end
  puts "  marks (wall s since the first process loaded the profiler): " + d["marks"].sort_by { _2 }.map { |k, v| "#{k} #{format("%.2f", v)}" }.join(", ")
end

# The file jobs of all processes: when type checking started and ended per worker, and the
# slowest files.
rows = Dir.glob(File.join(ARGV.fetch(0), "*.json")).flat_map do |path|
  d = JSON.parse(File.read(path))
  d.fetch("files", []).map { [d["pid"], *_1] }
end
unless rows.empty?
  puts "== file jobs"
  rows.group_by(&:first).each do |pid, rs|
    tc = rs.select { _2 == "typecheck" }
    va = rs.select { _2 == "validate" }
    puts format("  worker %d: %d typecheck (%.2f s CPU), %d validate (%.2f s CPU); first job at %.2f, last ends at %.2f", pid, tc.size, tc.sum { _6 }, va.size, va.sum { _6 }, rs.map { _4 }.min, rs.map { _5 }.max)
  end
  tc = rows.select { _2 == "typecheck" }.sort_by { -_6 }
  total = tc.sum { _6 }
  puts format("  slowest typecheck files (of %d, %.2f s CPU):", tc.size, total)
  tc.first(10).each { puts format("    %6.2f s %5.1f%%  %s", _6, 100 * _6 / total, _3) }
  sorted = tc.map { _6 }.sort
  puts format("  median %.3f s, p90 %.3f s", sorted[sorted.size / 2], sorted[(sorted.size * 0.9).floor])
end
