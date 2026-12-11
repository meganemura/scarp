# PROTOTYPE (docs/hybrid-steep.md): makes each Steep worker hand the type check of its Ruby
# files to a resident `scarp serve`, and keeps everything else of Steep: the master, the
# Steepfile, the job assignment, the LSP messages, the formatter, and the output.
#
#   SCARP_BIN=/path/to/scarp RUBYOPT=-r/path/to/scarp_typecheck.rb bundle exec steep check
#
# SCARP_SIGNATURES=1 sends signature validation to scarp as well. SCARP_LEVEL=worker also
# keeps each worker from loading Steep's own RBS environment (it then answers nothing but
# diagnostics), and SCARP_LEVEL=master also keeps the master from loading it, which the master
# does only to list library signature files, which `steep check` does not validate.
#
# Each worker process starts its own server when it builds its `TypeCheckService`, after the
# fork, so the server's fresh type variables and caches follow that worker's files in that
# worker's order, as the worker's own would. What comes back is diagnostics only: the
# `SourceFile` keeps its text and gets no typing, so a request that reads a Ruby file's typing
# in a patched language server finds none.

module ScarpTypecheck
  # The pipe to one `scarp serve`.
  class Client
    def initialize(steepfile)
      bin = ENV.fetch("SCARP_BIN", "scarp")
      @io = IO.popen([bin, "serve", "--steepfile=#{steepfile}"], "r+b", chdir: File.dirname(steepfile))
    end

    def ruby(target, path, text)
      bytes = text.b
      @io.write("ruby #{target} #{path} #{bytes.bytesize}\n", bytes)
      answer
    end

    def signature(target, path)
      @io.write("signature #{target} #{path}\n")
      answer
    end

    def ping
      @io.write("ping\n")
      @io.gets
    end

    private

    def answer
      line = @io.gets or raise "scarp serve exited"
      json = JSON.parse(line)
      raise "scarp serve: #{json["error"]}" if json["error"]
      json.fetch("diagnostics")
    end
  end

  # The range Steep's formatter asks a diagnostic's location for.
  Location = Struct.new(:lsp) do
    def as_lsp_range = lsp
  end

  # A diagnostic of Steep's own class, so the formatter finds the severity the target's
  # configuration gives that class and the tags it gives `DeprecatedReference`, with the
  # message and range scarp computed.
  def self.diagnostic(namespace, d)
    klass = namespace.const_get(d.fetch("code").split("::", 2).last, false)
    message = d.fetch("message")
    range = {
      start: { line: d["start"]["line"], character: d["start"]["character"] },
      end: { line: d["end"]["line"], character: d["end"]["character"] },
    }
    klass.allocate.tap do |obj|
      obj.define_singleton_method(:full_message) { message }
      obj.define_singleton_method(:header_line) { message.lines.first.chomp }
      obj.define_singleton_method(:diagnostic_code) { d.fetch("code") }
      obj.define_singleton_method(:location) { Location.new(range) }
    end
  end

  def self.level = ENV.fetch("SCARP_LEVEL", "typecheck")
  def self.thin_worker? = %w[worker master].include?(level)

  module Service
    def initialize(project:)
      @scarp = Client.new(project.steepfile_path.to_s)
      if ScarpTypecheck.thin_worker?
        # What `super` sets up, without a `SignatureService` per target.
        @project = project
        @source_files = {}
        @signature_services = {}
        @signature_validation_diagnostics = project.targets.to_h { [_1.name, {}] }
      else
        super
      end
    end

    def update_signature(changes:)
      super unless ScarpTypecheck.thin_worker?
    end

    def typecheck_source(path:, target:)
      return unless target
      # A target whose signatures did not load keeps Steep's own report.
      return super unless ScarpTypecheck.thin_worker? || signature_services.fetch(target.name).current_subtyping

      text = source_files.fetch(path).content
      @scarp.ruby(target.name, path.to_s, text).map { ScarpTypecheck.diagnostic(Steep::Diagnostic::Ruby, _1) }
    end

    def validate_signature(path:, target:)
      thin = ScarpTypecheck.thin_worker?
      return super unless ENV["SCARP_SIGNATURES"] || thin
      # A library file: `steep check` validates none unless asked to.
      return thin ? [] : super if path.absolute?

      diagnostics = @scarp.signature(target.name, path.to_s).map { ScarpTypecheck.diagnostic(Steep::Diagnostic::Signature, _1) }
      signature_validation_diagnostics.fetch(target.name)[path] = diagnostics
    end
  end

  # `TypeCheckController#load` without the environment it loads per target only to list
  # the library signature files.
  module Controller
    def load(command_line_args:)
      return super unless ScarpTypecheck.level == "master"

      project.targets.each { files.add_library_path(_1) }
      loader = Steep::Services::FileLoader.new(base_dir: project.base_dir)
      contents = {}
      project.targets.each do |target|
        loader.each_path_in_target(target, command_line_args) do |path|
          absolute_path = project.absolute_path(path)
          files.add_path(absolute_path)
          content = absolute_path.read
          contents[path.to_s] = content
          if contents.size > 1000
            yield contents.dup
            contents.clear
          end
          inline_path_changes.add_source(path, content) if inline_path?(path)
        end
      end
      yield contents unless contents.empty?
    end
  end

  module RequireHook
    def require(name)
      result = super
      if name == "steep" && !ScarpTypecheck.instance_variable_get(:@installed)
        ScarpTypecheck.instance_variable_set(:@installed, true)
        require "json"
        Steep::Services::TypeCheckService.prepend(ScarpTypecheck::Service)
        Steep::Server::TypeCheckController.prepend(ScarpTypecheck::Controller)
      end
      result
    end
  end
end

Object.prepend(ScarpTypecheck::RequireHook)
