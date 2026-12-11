# Prints, from Steep 2.1.0 driven in-process the way a tool that embeds it does, the Ruby files
# of `scarp check --format=json` (docs/json-output.md) in the same text, so
# `tests/json_output_parity.rs` can compare the two line by line.
#
#   bundle exec ruby test/support/steep_json.rb [--severity-level=LEVEL] [--calls]   # in a project
#
# Steep's `TypeCheckService` checks every Ruby file of each target, in the order one `steep
# check` worker takes them, and the facts of each diagnostic come from where an embedding tool
# reads them: `typing.call_of(node:)` and `typing.type_of(node:)` on the finished typing, and the
# self type of a receiverless call from `TypeCheckService.type_check` run again with a cursor at
# the start of the call (`typing.cursor_context.context.self_type`). With `--calls`, the calls
# are `typing.method_calls`: each send of the tree asked through `call_of`, then the calls recorded
# on any other node, and the root of each untyped receiver chain gets the context at its start the
# same way, with what a tool reads of it (`method_context.method.defs`, `method_context.method_type`,
# `type_env[ivar]`). Those second checks run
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

def each_node(node, &blk)
  yield node
  node.children.each { each_node(_1, &blk) if _1.is_a?(Parser::AST::Node) }
end

# The innermost call whose argument list holds `node`: a `send` or `csend` reached from one of its
# arguments, climbing through receivers and argument expressions, and stopping at the body of a
# block, a method, or a class, which is no argument of the call around it.
SCOPES = %i[block numblock itblock def defs class module sclass].freeze
def enclosing_call(node, parents)
  child = node
  while (parent = parents[child])
    if %i[send csend].include?(parent.type)
      index = parent.children.index { _1.equal?(child) }
      return parent if index && index >= 2
    elsif SCOPES.include?(parent.type)
      return nil
    end
    child = parent
  end
  nil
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

# The arguments of a call node (a send's, or a `super`'s), as `"arguments"`, `"keywords"`,
# `"keyword_splats"`, and `"block_pass"` print them.
def arguments_of(typing, arguments)
  info = { arguments: [], keywords: [], splats: [], block_pass: nil }
  arguments.each do |arg|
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
  info
end

def arguments_json(info)
  out = +"\"arguments\":[" << info[:arguments].map { "{\"node\":#{json(_1)},\"type\":#{opt(_2)}}" }.join(",") << "]"
  out << ",\"keywords\":{" << info[:keywords].map { "#{json(_1)}:#{opt(_2)}" }.join(",") << "}"
  out << ",\"keyword_splats\":[" << info[:splats].map { opt(_1) }.join(",") << "]"
  out << ",\"block_pass\":#{opt(info[:block_pass][0])}" if info[:block_pass]
  out
end

# The names of the methods a typed call resolved to, `MethodName#to_s` of each method decl, each
# once, in the decls' order.
def method_decls_json(call)
  return "" unless call.is_a?(Steep::TypeInference::MethodCall::Typed)
  ",\"method_decls\":[" << call.method_decls.map { json(_1.method_name.to_s) }.uniq.join(",") << "]"
end

# A call of `--calls`, as parts: text, and the contexts it still waits for (`[:self_type,
# cursor]` and `[:root, cursor, ivar_name]`), which are type checks of their own and run after
# every file.
def call_site_parts(typing, send, block)
  key = block || send
  call = call_of(typing, key)
  receiver = send.children[0]
  receiver_type = receiver && type_of(typing, receiver)
  out = +"{\"method_name\":#{json(send.children[1].to_s)},\"node\":#{json(key.type.to_s)},#{range_json(send.loc.expression)}"
  out << ",\"kind\":#{opt(kind_of(call))}"
  out << ",\"receiver_type\":#{opt(call && type_string(call.receiver_type))},\"return_type\":#{opt(call && type_string(call.return_type))}"
  out << ",\"receiver\":" << (receiver ? "{\"node\":#{json(receiver.type.to_s)},\"type\":#{opt(receiver_type)}}" : "null")
  parts = [out]
  if receiver_type == "untyped"
    links = []
    node = receiver
    while node
      links << [node, type_of(typing, node)]
      node = receiver_send(node)&.children&.[](0)
    end
    # The root: the last node of the leading run of `untyped` nodes, where the type was lost.
    root = links.index { _2 != "untyped" }&.-(1) || links.size - 1
    text = +",\"receiver_chain\":["
    links.each_with_index do |(n, t), i|
      text << "," if i > 0
      text << "{\"node\":#{json(n.type.to_s)},#{range_json(n.loc.expression)},\"type\":#{opt(t)}"
      if i == root
        parts << text
        parts << [:root, n.loc.expression.begin_pos, n.type == :ivar ? n.children[0] : nil]
        text = +""
      end
      text << "}"
    end
    text << "]"
    parts << text
  end
  parts << +"," << arguments_json(arguments_of(typing, send.children.drop(2)))
  parts << method_decls_json(call)
  parts << [:self_type, send.loc.expression.begin_pos] unless receiver
  parts << "}"
  parts
end

# A call Steep records on a node that is no `send` of the tree, or on a send it builds: the call
# of a `super` or `zsuper` (or a block on one), and the calls of the nodes Steep builds for a
# `when` clause (`===`) and an operator assignment.
def built_call_json(typing, node, call, tree)
  out = +"{\"method_name\":#{json(call.method_name.to_s)},\"node\":#{json(node.type.to_s)},#{range_json(node.loc.expression)}"
  out << ",\"kind\":#{opt(kind_of(call))}"
  out << ",\"receiver_type\":#{json(type_string(call.receiver_type))},\"return_type\":#{json(type_string(call.return_type))}"
  out << ",\"built\":true" unless tree
  out << method_decls_json(call)
  out << "}"
end

def context_json(context)
  return nil unless context
  "{\"self_type\":#{json(context.self_type.to_s)},\"class_name\":#{json(context.module_context.class_name.to_s)}" \
    ",\"method_name\":#{opt(context.method_context&.name&.to_s)}}"
end

# The context at the root of a receiver chain, with what an embedding tool reads of it there: for
# the method being defined, the signature files of its definitions (`method_context.method.defs`,
# each member's buffer name), or `null` when it has no definition, and whether it has a method
# type; for an instance variable, whether the type environment holds a type for it.
def root_context_json(context, ivar)
  return "\"context\":null" unless context
  out = +"\"context\":{\"self_type\":#{json(context.self_type.to_s)},\"class_name\":#{json(context.module_context.class_name.to_s)}"
  out << ",\"method_name\":#{opt(context.method_context&.name&.to_s)}"
  method = context.method_context
  if method
    files = method.method&.defs&.filter_map { _1.member.location&.buffer&.name&.to_s }
    out << ",\"method_signature\":{\"files\":#{files ? "[#{files.map { json(_1) }.join(",")}]" : "null"},\"method_type\":#{!method.method_type.nil?}}"
  else
    out << ",\"method_signature\":null"
  end
  out << "}"
  out << ",\"in_type_env\":#{!context.type_env[ivar].nil?}" if ivar
  out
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
  parents = {}.compare_by_identity
  if file.node
    each_node(file.node) { |n| n.children.each { parents[_1] = n if _1.is_a?(Parser::AST::Node) } }
  end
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
    if node && typing && !send && (around = enclosing_call(node, parents))
      row[:enclosing_call] = "{\"method_name\":#{json(around.children[1].to_s)},#{range_json(around.loc.expression)}," \
                             "#{arguments_json(arguments_of(typing, around.children.drop(2)))}}"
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
      asked = {}.compare_by_identity
      each_send(file.node) do |send, block|
        asked[block || send] = true
        sites << [path, target, counter, file.content, call_site_parts(typing, send, block)]
      end
      tree = {}.compare_by_identity
      each_node(file.node) { tree[_1] = true }
      built = typing.method_calls.reject { |node, _| asked.key?(node) }
      built.sort_by { |node, _| node.loc.expression.begin_pos }.each do |node, call|
        sites << [path, target, counter, file.content, [built_call_json(typing, node, call, tree.key?(node))]]
      end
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
context_at = lambda do |path, target, cursor, counter, text|
  contexts[[path, cursor]] ||= begin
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
  end[0]
end
reruns.each do |row, what, path, target, cursor, counter, text|
  context = context_at.(path, target, cursor, counter, text)
  case what
  when :context then row[:context] = context_json(context)
  when :self_type then row[:self_type] = context&.self_type&.to_s
  end
end
calls.transform_values! do |sites|
  sites.map do |path, target, counter, text, parts|
    parts.map do |part|
      next part if part.is_a?(String)
      context = context_at.(path, target, part[1], counter, text)
      case part[0]
      when :self_type then context ? ",\"self_type\":#{json(context.self_type.to_s)}" : ""
      when :root then "," + root_context_json(context, part[2])
      end
    end.join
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
    out << ",\"enclosing_call\":#{r[:enclosing_call]}" if r[:enclosing_call]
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
