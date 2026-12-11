# Runs what one `steep check` worker does, in this process, through
# `Steep::Services::TypeCheckService`, and times each phase: environment load, the update
# with every file, signature validation, then a type check of every Ruby file twice (cold,
# then with the definition and shape caches warm, as a language server sees an edit).
# With SUBTYPING_CROSSING=N it also times, on every Nth `Subtyping::Check#check`, what a
# per-call bridge to another process would add on the Ruby side: printing the relation's two
# types and reading each back through `RBS::Parser.parse_type` and `Factory#type`.
#
#   cd <project> && STEEP_PROF_DIR=<dir> bundle exec ruby -r .../profile.rb .../inprocess.rb
require "steep"
require "json"

def clock = Process.clock_gettime(Process::CLOCK_MONOTONIC)
def cpu = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)

def phase(name)
  w, c = clock, cpu
  r = yield
  $stdout.puts format("%-44s wall %7.2f s  cpu %7.2f s", name, clock - w, cpu - c)
  r
end

helper = Class.new do
  include Steep::Drivers::Utils::DriverHelper
  attr_accessor :steepfile
  def stdout = $stdout
  def stderr = $stderr
end.new

project = phase("project load (Steepfile)") { helper.load_config }

if (every = ENV["SUBTYPING_CROSSING"]&.to_i)
  $crossing = { calls: 0, sampled: 0, encode: 0.0, decode: 0.0, bytes: 0, unparsable: 0 }
  Steep::Subtyping::Check.prepend(Module.new do
    define_method(:check) do |relation, **kw|
      c = $crossing
      c[:calls] += 1
      if (c[:calls] % every).zero?
        c[:sampled] += 1
        t = Process.clock_gettime(Process::CLOCK_THREAD_CPUTIME_ID)
        strings = [relation.sub_type.to_s, relation.super_type.to_s]
        json = JSON.generate(strings)
        t1 = Process.clock_gettime(Process::CLOCK_THREAD_CPUTIME_ID)
        c[:encode] += t1 - t
        c[:bytes] += json.bytesize
        JSON.parse(json).each do |s|
          begin
            factory.type(RBS::Parser.parse_type(s, require_eof: true))
          rescue StandardError
            c[:unparsable] += 1
          end
        end
        c[:decode] += Process.clock_gettime(Process::CLOCK_THREAD_CPUTIME_ID) - t1
      end
      super(relation, **kw)
    end
  end)
end

service = phase("TypeCheckService.new (env load per target)") do
  Steep::Services::TypeCheckService.new(project: project)
end

loader = Steep::Services::FileLoader.new(base_dir: project.base_dir)
changes = {}
sources = []
signatures = []
project.targets.each do |target|
  loader.each_path_in_target(target) do |path|
    changes[path] ||= [Steep::Services::ContentChange.string((project.base_dir + path).read)]
    if target.possible_source_file?(path)
      sources << [target, path]
    elsif target.possible_signature_file?(path)
      signatures << [target, path]
    end
  end
end

phase("service.update (#{changes.size} files)") { service.update(changes: changes) }
phase("validate_signature (#{signatures.size} files)") do
  signatures.each { |target, path| service.validate_signature(path: path, target: target) }
end

times = {}
count = 0
phase("typecheck_source cold (#{sources.size} files)") do
  sources.each do |target, path|
    c = cpu
    count += service.typecheck_source(path: path, target: target)&.size || 0
    times[path] = cpu - c
  end
end
$stdout.puts "  diagnostics: #{count}"
warm = {}
phase("typecheck_source warm (same files again)") do
  sources.each do |target, path|
    c = cpu
    service.typecheck_source(path: path, target: target)
    warm[path] = cpu - c
  end
end
slow = times.max_by { _2 }
$stdout.puts format("  slowest file %s: cold %.2f s, warm %.2f s", slow[0], slow[1], warm[slow[0]])
med = ->(xs) { xs.sort[xs.size / 2] }
$stdout.puts format("  median file: cold %.3f s, warm %.3f s", med.(times.values), med.(warm.values))

if $crossing
  c = $crossing
  $stdout.puts format("subtyping checks %d, sampled %d: encode %.1f us, decode %.1f us, %.0f bytes per call; %d of %d types do not read back",
    c[:calls], c[:sampled], 1e6 * c[:encode] / c[:sampled], 1e6 * c[:decode] / c[:sampled], c[:bytes].to_f / c[:sampled], c[:unparsable], 2 * c[:sampled])
end
