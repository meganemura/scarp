# Times where `steep check` spends its time, with no profiler gem: loaded with `-r` (through
# RUBYOPT, so the `bundle exec` process, which loads Steep in place, has it too), it prepends
# timing wrappers onto Steep and RBS methods once `require "steep"` returns, and each process
# (the master and every forked worker) writes one JSON file into $STEEP_PROF_DIR at exit.
#
# Time is thread CPU time, attributed to the innermost wrapped method on the thread's stack
# (exclusive), so the categories of one process add up to its CPU time; the outermost entry of
# each category is also kept (inclusive). Thread CPU, not wall, because a worker's reader thread
# blocks on its pipe most of the run and wall time would charge that wait to whatever it wraps.
#
# STEEP_PROF_LEVEL=coarse wraps the phases only; `fine` (the default) also wraps the hot calls
# inside the type construction (subtyping, shapes, Factory conversions, node synthesis), which
# costs some overhead that the coarse run measures.

module SteepProf
  CPU = Process::CLOCK_THREAD_CPUTIME_ID
  WALL = Process::CLOCK_MONOTONIC

  @excl = Hash.new(0.0)
  @incl = Hash.new(0.0)
  @count = Hash.new(0)
  @marks = {}
  @first = {}
  @last = {}
  @role = "master"
  @installed = false
  @mutex = Mutex.new

  class << self
    attr_reader :excl, :incl, :count, :marks
    attr_accessor :role

    def epoch
      @epoch ||= (ENV["STEEP_PROF_EPOCH"] ||= Process.clock_gettime(WALL).to_s).to_f
    end

    def mark(name)
      @marks[name] ||= Process.clock_gettime(WALL) - epoch
    end

    def state
      Thread.current[:steep_prof] ||= { stack: [], seg: Process.clock_gettime(CPU), depth: Hash.new(0), outer: {} }
    end

    def enter(cat)
      now = Process.clock_gettime(CPU)
      s = state
      top = s[:stack].last
      @excl[top] += now - s[:seg] if top
      s[:stack].push(cat)
      s[:seg] = now
      if s[:depth][cat] == 0
        s[:outer][cat] = now
      end
      s[:depth][cat] += 1
      @count[cat] += 1
      @first[cat] ||= Process.clock_gettime(WALL) - epoch if @count[cat] == 1
    end

    def leave(cat)
      now = Process.clock_gettime(CPU)
      s = state
      @excl[cat] += now - s[:seg]
      s[:stack].pop
      s[:seg] = now
      s[:depth][cat] -= 1
      if s[:depth][cat] == 0
        @incl[cat] += now - s[:outer][cat]
        @last[cat] = Process.clock_gettime(WALL) - epoch if @count[cat] < 1000 || (@count[cat] % 1000).zero?
      end
    end

    def wrap(owner, meth, cat, singleton: false)
      target = singleton ? owner.singleton_class : owner
      return unless target.method_defined?(meth) || target.private_method_defined?(meth)
      priv = target.private_method_defined?(meth)
      m = Module.new
      m.module_eval <<~RUBY, __FILE__, __LINE__ + 1
        def #{meth}(...)
          SteepProf.enter(#{cat.inspect})
          begin
            super
          ensure
            SteepProf.leave(#{cat.inspect})
          end
        end
      RUBY
      m.send(:private, meth) if priv
      target.prepend(m)
    end

    def reset_after_fork
      @excl = Hash.new(0.0)
      @incl = Hash.new(0.0)
      @count = Hash.new(0)
      @marks = {}
      @first = {}
      @last = {}
      @files = []
      @role = "worker"
      Thread.current[:steep_prof] = nil
      @cpu_at_fork = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
      mark("fork")
    end

    def install
      return if @installed
      @installed = true
      fine = ENV.fetch("STEEP_PROF_LEVEL", "fine") == "fine"
      s = Steep
      wrap(s::Drivers::Utils::DriverHelper, :load_config, "project_load (Steepfile, collection lock)")
      wrap(s::Services::SignatureService, :load_from, "signature_service other", singleton: true)
      wrap(RBS::Environment, :from_loader, "rbs env load (parse RBS files)", singleton: true)
      wrap(RBS::Environment, :resolve_type_names, "rbs env resolve")
      %i[build_instance build_singleton build_interface build_singleton0].each do
        wrap(RBS::DefinitionBuilder, _1, "rbs definition building")
      end
      %i[instance_ancestors singleton_ancestors interface_ancestors one_instance_ancestors one_singleton_ancestors].each do
        wrap(RBS::DefinitionBuilder::AncestorBuilder, _1, "rbs definition building")
      end
      wrap(s::Services::TypeCheckService, :validate_signature, "signature validation")
      wrap(s::Services::TypeCheckService, :typecheck_source, "typecheck_source other (ignores, diagnostics)")
      s::Services::TypeCheckService.prepend(FileLog)
      wrap(s::Services::TypeCheckService, :update, "service update (file contents)")
      wrap(s::Source, :parse, "ruby parse + annotations", singleton: true)
      wrap(s::Services::TypeCheckService, :type_check, "type construction (other)", singleton: true)
      wrap(s::Server::TypeCheckWorker, :handle_job, "worker job other")
      wrap(s::Diagnostic::LSPFormatter, :format, "diagnostic formatting")
      wrap(LanguageServer::Protocol::Transport::Io::Writer, :write, "ipc write (JSON generate + pipe)")
      wrap(JSON, :parse, "ipc read (JSON parse)", singleton: true)
      wrap(s::Drivers::Check, :print_typecheck_result, "output (expectations, printing)")
      wrap(s::Server::Master, :start, "master loop")
      if fine
        wrap(s::Subtyping::Check, :check, "subtyping check")
        wrap(s::Interface::Builder, :shape, "interface builder shape")
        %i[type type_1 method_type method_type_1].each { wrap(s::AST::Types::Factory, _1, "factory conversion") }
        wrap(s::TypeConstruction, :synthesize, "type construction (other)")
        wrap(s::TypeConstruction, :type_method_call, "method call resolution")
        wrap(s::TypeConstruction, :try_method_type, "method call resolution")
        wrap(s::TypeConstruction, :type_send, "method call resolution")
      end
      mark("steep_required")
    end

    def dump
      dir = ENV["STEEP_PROF_DIR"] or return
      cpu = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
      mark("exit")
      data = {
        pid: Process.pid, role: @role, marks: @marks, process_cpu: cpu,
        cpu_at_fork: @cpu_at_fork, cpu_at_preload: @cpu_at_preload, wall_before_preload: @wall_before_preload,
        excl: @excl, incl: @incl, count: @count, files: @files || [], first: @first, last: @last,
      }
      File.write(File.join(dir, "#{@role}-#{Process.pid}.json"), JSON.generate(data))
    end

    attr_accessor :cpu_at_preload, :wall_before_preload
  end

  # One row per file job, so the report can show the slowest files and when each worker
  # started and finished its type checking on the wall clock.
  module FileLog
    def typecheck_source(path:, target:)
      SteepProf.log_file(:typecheck, path) { super }
    end

    def validate_signature(path:, target:)
      SteepProf.log_file(:validate, path) { super }
    end
  end

  def self.log_file(kind, path)
    w = Process.clock_gettime(WALL) - epoch
    c = Process.clock_gettime(CPU)
    yield
  ensure
    (@files ||= []) << [kind, path.to_s, w, Process.clock_gettime(WALL) - epoch, Process.clock_gettime(CPU) - c]
  end

  module RequireHook
    def require(name)
      if name == "steep" && !SteepProf.marks["require_steep_start"]
        SteepProf.mark("require_steep_start")
        SteepProf.enter("require steep (gems)")
        begin
          r = super
        ensure
          SteepProf.leave("require steep (gems)")
        end
        SteepProf.install
        r
      else
        super
      end
    end
  end

  module ForkHook
    def _fork
      pid = super
      SteepProf.reset_after_fork if pid == 0
      pid
    end
  end
end

SteepProf.cpu_at_preload = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
SteepProf.epoch
if (start = ENV.delete("STEEP_PROF_SHELL_START"))
  SteepProf.wall_before_preload = Process.clock_gettime(Process::CLOCK_REALTIME) - start.to_f / 1e9
end
SteepProf.mark("preload")
require "json"
Object.prepend(SteepProf::RequireHook)
Process.singleton_class.prepend(SteepProf::ForkHook)
at_exit { SteepProf.dump }
