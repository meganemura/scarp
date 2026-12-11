# Prints, from Steep 2.1.0 driven in-process the way a tool that embeds it does, the Ruby files
# of `scarp check --format=json` (docs/json-output.md) in the same text, so
# `tests/json_output_parity.rs` can compare the two line by line.
#
#   bundle exec ruby test/support/steep_json.rb [--severity-level=LEVEL]   # in a project
#
# Steep's `TypeCheckService` checks every Ruby file of each target, in the order one `steep
# check` worker takes them, and the facts of each diagnostic come from where an embedding tool
# reads them: `typing.call_of(node:)` and `typing.type_of(node:)` on the finished typing, and the
# self type of a receiverless call from `TypeCheckService.type_check` run again with a cursor at
# the start of the call (`typing.cursor_context.context.self_type`). Those second checks run
# after every file, from the fresh variable counter the file's check started from, so they
# change no name the files print. Signature files are left out: they hold no call.

require "steep"

# The files are read as `steep check` reads them under a UTF-8 locale; under `LANG=C` Ruby would
# read them as US-ASCII and Steep would keep no data for a file with a non-ASCII literal.
Encoding.default_external = Encoding::UTF_8

severity_level = :warning
with_calls = false
ARGV.each do |arg|
  case arg
  when /\A--severity-level=(\w+)\z/ then severity_level = $1.to_sym
  when "--calls" then with_calls = true
  else abort "unknown option #{arg}"
  end
end

def json(s)
  out = +'"'
  s.each_char do |c|
    out << case c
           when '"' then '\\"'
           when "\\" then "\\\\"
           when "\n" then "\\n"
           when "\r" then "\\r"
           when "\t" then "\\t"
           when "\b" then "\\b"
           when "\f" then "\\f"
           else c.ord < 0x20 ? format("\\u%04x", c.ord) : c
           end
  end
  out << '"'
end

def opt(s) = s.nil? ? "null" : json(s)

def type_string(type)
  type = type.type if type.is_a?(Steep::AST::Types::Logic::Env)
  type.to_s
end

def type_of(typing, node)
  type_string(typing.type_of(node: node))
rescue Steep::Typing::UnknownNodeError
  nil
end

FRESH = Steep::AST::Types::Var
def fresh_counter = FRESH.instance_variable_get(:@max) || 0
def fresh_counter=(n)
  FRESH.instance_variable_set(:@max, n)
end

steepfile = Pathname("Steepfile").realpath
project = Steep::Project.new(steepfile_path: steepfile)
Steep::Project::DSL.parse(project, steepfile.read, filename: steepfile.to_s)
loader = Steep::Services::FileLoader.new(base_dir: project.base_dir)
changes = {}
project.targets.each do |target|
  loader.each_path_in_target(target) do |path|
    changes[path] ||= [Steep::Services::ContentChange.string((project.base_dir + path).read)]
  end
end
service = Steep::Services::TypeCheckService.new(project: project)
service.update(changes: changes)

severities = { 1 => "error", 2 => "warning", 3 => "information", 4 => "hint" }
levels = { error: 1, warning: 2, information: 3, hint: 4 }
keep = levels.fetch(severity_level)

ruby_paths = []
project.targets.each do |target|
  loader.each_path_in_target(target) do |path|
    next if ruby_paths.any? { _1[0] == path }
    next if project.targets.any? { _1.possible_signature_file?(path) }
    owner = project.target_for_source_path(path) or next
    ruby_paths << [path, owner] if owner == target
  end
end
saved = project.targets.flat_map do |t|
  loader.each_path_in_patterns(t.source_pattern).to_a + loader.each_path_in_patterns(t.signature_pattern).to_a
end.to_set
signature_paths = []
project.targets.each do |target|
  loader.each_path_in_target(target) do |path|
    next unless target.possible_signature_file?(path)
    next if signature_paths.any? { _1[0] == path }
    owner = project.target_for_signature_path(path) or next
    signature_paths << [path, owner]
  end
end


# `{"start":...,"end":...}` of a `Parser::Source::Range` or an `RBS::Location`, lines from 1 and
# columns in characters, as the LSP formatter counts them.
def range_json(loc)
  return "\"start\":null,\"end\":null" unless loc
  if loc.is_a?(RBS::Location)
    l1, c1, l2, c2 = loc.start_line, loc.start_column, loc.end_line, loc.end_column
  else
    l1, c1, l2, c2 = loc.line, loc.column, loc.last_line, loc.last_column
  end
  "\"start\":{\"line\":#{l1},\"column\":#{c1}},\"end\":{\"line\":#{l2},\"column\":#{c2}}"
end

def cursor_of(loc)
  loc.is_a?(RBS::Location) ? loc.start_pos : loc.begin_pos
end

def kind_of(call)
  case call
  when nil then nil
  when Steep::TypeInference::MethodCall::Typed then "typed"
  when Steep::TypeInference::MethodCall::Untyped then "untyped"
  when Steep::TypeInference::MethodCall::NoMethodError then "no_method"
  when Steep::TypeInference::MethodCall::Error then "error"
  end
end

def call_of(typing, node)
  typing.call_of(node: node)
rescue Steep::Typing::UnknownNodeError
  nil
end

def receiver_send(node)
  case node.type
  when :send, :csend then node
  when :block, :numblock, :itblock then node.children[0] if %i[send csend].include?(node.children[0].type)
  end
end

# Every `send` and `csend` in pre-order, each with the block it is the call of.
def each_send(node, block = nil, &blk)
  yield node, block if %i[send csend].include?(node.type)
  is_block = %i[block numblock itblock].include?(node.type)
  node.children.each_with_index do |c, i|
    each_send(c, is_block && i == 0 ? node : nil, &blk) if c.is_a?(Parser::AST::Node)
  end
end

def call_site_json(typing, send, block)
  key = block || send
  call = call_of(typing, key)
  receiver = send.children[0]
  receiver_type = receiver && type_of(typing, receiver)
  out = +"{\"method_name\":#{json(send.children[1].to_s)},\"node\":#{json(key.type.to_s)},#{range_json(send.loc.expression)}"
  out << ",\"kind\":#{opt(kind_of(call))}"
  out << ",\"receiver_type\":#{opt(call && type_string(call.receiver_type))},\"return_type\":#{opt(call && type_string(call.return_type))}"
  out << ",\"receiver\":" << (receiver ? "{\"node\":#{json(receiver.type.to_s)},\"type\":#{opt(receiver_type)}}" : "null")
  if receiver_type == "untyped"
    links = []
    node = receiver
    while node
      links << "{\"node\":#{json(node.type.to_s)},#{range_json(node.loc.expression)},\"type\":#{opt(type_of(typing, node))}}"
      node = receiver_send(node)&.children&.[](0)
    end
    out << ",\"receiver_chain\":[" << links.join(",") << "]"
  end
  out << "}"
end

def context_json(context)
  return nil unless context
  "{\"self_type\":#{json(context.self_type.to_s)},\"class_name\":#{json(context.module_context.class_name.to_s)}" \
    ",\"method_name\":#{opt(context.method_context&.name&.to_s)}}"
end

files = {}
heads = {}
calls = {}
reruns = []
ruby_paths.each do |path, target|
  counter = fresh_counter
  diagnostics = service.typecheck_source(path: path, target: target) || []
  file = service.source_files[path]
  group = project.group_for_source_path(path) || target
  formatter = Steep::Diagnostic::LSPFormatter.new(group.code_diagnostics_config)
  typing = file.typing
  rows = diagnostics.filter_map do |d|
    lsp = formatter.format(d) or next
    next unless lsp[:severity] <= keep
    row = { lsp: lsp, header: d.header_line }
    if typing && d.location && typing.errors.any? { _1.equal?(d) }
      reruns << [row, :context, path, target, cursor_of(d.location), counter, file.content]
    end
    node = d.respond_to?(:node) ? d.node : nil
    send = case node&.type
           when :send, :csend then node
           when :block, :numblock, :itblock then node.children[0] if %i[send csend].include?(node.children[0].type)
           end
    if send && typing
      call = call_of(typing, node)
      info = { call: call, arguments: [], keywords: [], splats: [], block_pass: nil }
      send.children.drop(2).each do |arg|
        next unless arg.is_a?(Parser::AST::Node)
        case arg.type
        when :kwargs
          arg.children.each do |item|
            case item.type
            when :pair
              key, value = item.children
              info[:keywords] << [key.children[0].to_s, type_of(typing, value)] if key.type == :sym
            when :kwsplat
              info[:splats] << type_of(typing, item.children[0])
            end
          end
        when :block_pass
          info[:block_pass] = [arg.children[0] && type_of(typing, arg.children[0])]
        else
          info[:arguments] << [arg.type.to_s, type_of(typing, arg)]
        end
      end
      if send.children[0].nil?
        reruns << [info, :self_type, path, target, node.loc.expression.begin_pos, counter, file.content]
      end
      row[:call] = info
    end
    row
  end

  # `SourceFile`'s state, and the code the type checker left unchecked.
  head = +""
  if file.errors
    d = file.errors[0]
    reason = d.is_a?(Steep::Diagnostic::Ruby::AnnotationSyntaxError) ? "annotation_syntax_error" : "syntax_error"
    head << ",\"status\":\"syntax_error\",\"unchecked\":[{\"reason\":\"#{reason}\",#{range_json(d.location)},\"message\":#{json(d.header_line)}}],\"stats\":null"
  elsif typing
    unchecked = typing.errors.grep(Steep::Diagnostic::Ruby::UnexpectedError).map do |d|
      "{\"reason\":\"unexpected_error\",#{range_json(d.location)},\"message\":#{json(d.header_line)}}"
    end
    counts = Hash.new(0)
    typing.method_calls.each_value do |call|
      case call
      when Steep::TypeInference::MethodCall::Typed then counts[:typed] += 1
      when Steep::TypeInference::MethodCall::Untyped then counts[:untyped] += 1
      else counts[:error] += 1
      end
    end
    head << ",\"status\":\"typed\",\"unchecked\":[#{unchecked.join(",")}]"
    head << ",\"stats\":{\"typed_calls\":#{counts[:typed]},\"untyped_calls\":#{counts[:untyped]},\"error_calls\":#{counts[:error]}}"
    if with_calls && file.node
      sites = []
      each_send(file.node) { |send, block| sites << call_site_json(typing, send, block) }
      calls[path] = sites
    end
  else
    reason =
      if service.signature_services.fetch(target.name).current_subtyping.nil?
        "signature_error"
      elsif !(project.base_dir + path).binread.force_encoding(Encoding::UTF_8).valid_encoding?
        "encoding_error"
      else
        "unexpected_error"
      end
    head << ",\"status\":\"no_data\",\"unchecked\":[{\"reason\":\"#{reason}\",\"start\":null,\"end\":null,\"message\":null}],\"stats\":null"
  end
  if saved.include?(path)
    files[path] = rows
    heads[path] = head
  end
end

# Signature files, validated after every Ruby file as a `steep check` worker queues them.
signature_formatter = Steep::Diagnostic::LSPFormatter.new({}, **{})
signature_paths.each do |path, target|
  service.validate_signature(path: path, target: target)
  diagnostics = service.signature_validation_diagnostics.fetch(target.name)[path] || []
  rows = diagnostics.filter_map do |d|
    lsp = signature_formatter.format(d) or next
    next unless lsp[:severity] <= keep
    { lsp: lsp, header: d.header_line }
  end
  files[path] = rows if saved.include?(path)
end

# One type check per cursor, as an embedding tool asks Steep for the context at a position.
contexts = {}
reruns.each do |row, what, path, target, cursor, counter, text|
  context = contexts[[path, cursor]] ||= begin
    signature_service = service.signature_services.fetch(target.name)
    subtyping = signature_service.current_subtyping
    source = Steep::Source.parse(text, path: path, factory: subtyping.factory)
    after = fresh_counter
    self.fresh_counter = counter
    typing = Steep::Services::TypeCheckService.type_check(
      source: source, subtyping: subtyping, constant_resolver: signature_service.latest_constant_resolver, cursor: cursor
    )
    self.fresh_counter = after
    [typing.cursor_context.context]
  end
  case what
  when :context then row[:context] = context_json(context[0])
  when :self_type then row[:self_type] = context[0]&.self_type&.to_s
  end
end

def call_json(info)
  call = info[:call]
  out = +"{"
  if call
    out << "\"method_name\":#{json(call.method_name.to_s)},\"receiver_type\":#{json(type_string(call.receiver_type))}"
    out << ",\"return_type\":#{json(type_string(call.return_type))}"
  else
    out << "\"method_name\":null,\"receiver_type\":null,\"return_type\":null"
  end
  out << ",\"arguments\":[" << info[:arguments].map { "{\"node\":#{json(_1)},\"type\":#{opt(_2)}}" }.join(",") << "]"
  out << ",\"keywords\":{" << info[:keywords].map { "#{json(_1)}:#{opt(_2)}" }.join(",") << "}"
  out << ",\"keyword_splats\":[" << info[:splats].map { opt(_1) }.join(",") << "]"
  out << ",\"block_pass\":#{opt(info[:block_pass][0])}" if info[:block_pass]
  out << ",\"self_type\":#{json(info[:self_type])}" if info[:self_type]
  out << "}"
end

# What the Steepfile says of each target: its files, the library directories its environment
# loader reads (`load` adds `stringio` first), and the state of its rbs collection.
def clean(path) = Pathname(path).cleanpath.to_s

def collection_json(project, target)
  config = target.options.collection_config_path or return "null"
  config = project.absolute_path(config)
  lock = target.options.collection_lock_path
  directory = nil
  result = target.options.load_collection_lock
  status, message =
    case result
    when RBS::Collection::Config::Lockfile
      directory = result.fullpath
      ["installed", nil]
    when Pathname
      if result == target.options.collection_config_path
        ["config_missing", "rbs-collection configuration is missing: `#{result}`"]
      else
        ["lockfile_missing", "Run `rbs collection install` to generate missing lockfile: `#{result}`"]
      end
    when YAML::SyntaxError
      ["broken", "rbs-collection setup is broken:"]
    when RBS::Collection::Config::CollectionNotAvailable
      lockfile = RBS::Collection::Config::Lockfile.from_lockfile(lockfile_path: lock, data: YAML.load_file(lock))
      directory = lockfile.fullpath
      ["not_installed", "Run `rbs collection install` to set up RBS files for gems"]
    end
  "{\"config\":#{json(config.to_s)},\"lockfile\":#{json(lock.to_s)},\"status\":#{json(status)}" \
    ",\"message\":#{opt(message)},\"directory\":#{opt(directory && clean(directory))}}"
end

targets = project.targets.map do |target|
  sources = ruby_paths.select { _2 == target }.map { _1[0].to_s }.sort
  signatures = signature_paths.select { _2 == target }.map { _1[0].to_s }.sort
  env_loader = target.new_env_loader
  if env_loader.core_root && env_loader.libs.none? { _1.name == "stringio" }
    env_loader.add(library: "stringio", version: nil)
  end
  libraries =
    begin
      dirs = []
      env_loader.each_dir do |source, dir|
        name, version = source.is_a?(RBS::EnvironmentLoader::Library) ? [source.name, source.version] : ["core", nil]
        dirs << "{\"name\":#{json(name)},\"version\":#{opt(version&.to_s)},\"path\":#{json(clean(dir))}}"
      end
      "[#{dirs.join(",")}],\"library_error\":null"
    rescue RBS::EnvironmentLoader::UnknownLibraryError => e
      "null,\"library_error\":#{json(e.message)}"
    end
  "\n{\"name\":#{json(target.name.to_s)},\"source_files\":[#{sources.map { json(_1) }.join(",")}]" \
    ",\"signature_files\":[#{signatures.map { json(_1) }.join(",")}],\"libraries\":#{libraries}" \
    ",\"collection\":#{collection_json(project, target)}}"
end

out = +"{\"version\":1,\"files\":["
files.keys.sort_by(&:to_s).each_with_index do |path, i|
  out << "," if i > 0
  kind = heads.key?(path) ? "ruby" : "signature"
  out << "\n{\"path\":#{json(path.to_s)},\"kind\":\"#{kind}\"#{heads[path]},\"diagnostics\":["
  rows = files[path].sort_by do |r|
    range = r[:lsp][:range]
    [range[:start][:line], range[:start][:character], range[:end][:line], range[:end][:character],
     r[:lsp][:code], severities.fetch(r[:lsp][:severity]), r[:lsp][:message]]
  end
  rows.each_with_index do |r, j|
    lsp = r[:lsp]
    range = lsp[:range]
    out << "," if j > 0
    out << "\n {\"code\":#{json(lsp[:code])},\"severity\":\"#{severities.fetch(lsp[:severity])}\""
    out << ",\"start\":{\"line\":#{range[:start][:line] + 1},\"column\":#{range[:start][:character]}}"
    out << ",\"end\":{\"line\":#{range[:end][:line] + 1},\"column\":#{range[:end][:character]}}"
    out << ",\"header\":#{json(r[:header])},\"message\":#{json(lsp[:message])}"
    out << ",\"call\":#{call_json(r[:call])}" if r[:call]
    out << ",\"context\":#{r[:context]}" if r[:context]
    out << "}"
  end
  out << "]"
  if (sites = calls[path])
    out << "\n,\"calls\":[" << sites.map { "\n  #{_1}" }.join(",") << "]"
  end
  out << "}"
end
out << "\n],\"targets\":[" << targets.join(",") << "\n]}\n"
print out
