# Runs each Ruby file through Steep's `TypeCheckService#type_check_file` against the core
# signatures, and prints what `steep check` would report on it with every diagnostic an error
# (`Diagnostic::Ruby.all_error`), in the form `tests/type_check_service_parity.rs` prints scarp's.
#
#   bundle exec ruby test/support/steep_type_check_service.rb FILE...
#
# For each file: `== FILE`, then `syntax` (the file did not parse), `typed` (it was type
# checked), or `none` (no data), then each diagnostic as
# `<start line>:<start character>-<end line>:<end character> <code> <message as JSON>` with
# zero-based lines as LSP counts them, then for a typed file each node of the tree, parents
# first, as `node <type> <range>`.

require "steep"
require "json"

loader = RBS::EnvironmentLoader.new
signatures = Steep::Services::SignatureService.load_from(loader, implicitly_returns_nil: true)
subtyping = signatures.current_subtyping or abort "the core signatures did not load"
project = Steep::Project.new(steepfile_path: Pathname(Dir.pwd) + "Steepfile")
service = Steep::Services::TypeCheckService.new(project: project)
formatter = Steep::Diagnostic::LSPFormatter.new(Steep::Diagnostic::Ruby.all_error)
target = Struct.new(:name).new(:test)

def range(r)
  "#{r[:start][:line]}:#{r[:start][:character]}-#{r[:end][:line]}:#{r[:end][:character]}"
end

def walk(node, out)
  return unless node.is_a?(Parser::AST::Node)
  e = node.location.expression
  out << "node #{node.type} #{e ? range(e.as_lsp_range) : "nil"}\n"
  node.children.each { walk(_1, out) }
end

ARGV.each do |path|
  text = File.read(path)
  file = service.send(:type_check_file, target: target, subtyping: subtyping, path: Pathname(path), text: text) do
    signatures.latest_constant_resolver
  end
  out = +"== #{path}\n"
  out << (file.errors ? "syntax\n" : file.typing ? "typed\n" : "none\n")
  file.diagnostics.each do |d|
    lsp = formatter.format(d) or next
    out << "#{range(lsp[:range])} #{lsp[:code]} #{JSON.generate(lsp[:message])}\n"
  end
  walk(file.node, out) if file.node
  print out
end
