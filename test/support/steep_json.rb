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
ARGV.each do |arg|
  case arg
  when /\A--severity-level=(\w+)\z/ then severity_level = $1.to_sym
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
saved = project.targets.flat_map { |t| loader.each_path_in_patterns(t.source_pattern).to_a }.to_set

files = {}
reruns = []
ruby_paths.each do |path, target|
  counter = fresh_counter
  diagnostics = service.typecheck_source(path: path, target: target) || []
  file = service.source_files[path]
  group = project.group_for_source_path(path) || target
  formatter = Steep::Diagnostic::LSPFormatter.new(group.code_diagnostics_config)
  rows = diagnostics.filter_map do |d|
    lsp = formatter.format(d) or next
    next unless lsp[:severity] <= keep
    row = { lsp: lsp, header: d.header_line }
    node = d.respond_to?(:node) ? d.node : nil
    send = case node&.type
           when :send, :csend then node
           when :block, :numblock, :itblock then node.children[0] if %i[send csend].include?(node.children[0].type)
           end
    if send && file.typing
      typing = file.typing
      call = begin
        typing.call_of(node: node)
      rescue Steep::Typing::UnknownNodeError
        nil
      end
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
        reruns << [info, path, target, node.loc.expression.begin_pos, counter, file.content]
      end
      row[:call] = info
    end
    row
  end
  files[path] = rows if saved.include?(path)
end

reruns.each do |info, path, target, cursor, counter, text|
  signature_service = service.signature_services.fetch(target.name)
  subtyping = signature_service.current_subtyping
  source = Steep::Source.parse(text, path: path, factory: subtyping.factory)
  after = fresh_counter
  self.fresh_counter = counter
  typing = Steep::Services::TypeCheckService.type_check(
    source: source, subtyping: subtyping, constant_resolver: signature_service.latest_constant_resolver, cursor: cursor
  )
  self.fresh_counter = after
  info[:self_type] = typing.cursor_context.context&.self_type&.to_s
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

out = +"{\"version\":1,\"files\":["
files.keys.sort_by(&:to_s).each_with_index do |path, i|
  out << "," if i > 0
  out << "\n{\"path\":#{json(path.to_s)},\"kind\":\"ruby\",\"diagnostics\":["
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
    out << "}"
  end
  out << "]}"
end
out << "\n]}\n"
print out
