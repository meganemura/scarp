# Type checks Ruby files with Steep 2.2.0's TypeCheckService.type_check and prints every Ruby
# diagnostic of each, in the form `scarp steep-typecheck` prints (src/construction/debug.rs):
#
#   bundle exec ruby test/support/steep_typecheck.rb [--sig PATH]... [--lib NAME]... FILE...
#
# The environment holds the core signatures of the rbs gem, each library NAME, and each PATH, as
# RBS::EnvironmentLoader loads them. Each FILE prints `== FILE`, then one line per diagnostic of
# `typing.errors`, in the order Steep added them and with no severity filtering:
# `START_LINE:START_COL-END_LINE:END_COL CODE HEADER_LINE`, lines 1-based and columns in
# characters, 0-based. A diagnostic without a location prints `-` for its range. A file Steep
# does not type check (a syntax error, an annotation syntax error) prints `skip`.

require "steep"

# Steep reads a project as UTF-8 on any usual locale; a C locale would read it as US-ASCII.
Encoding.default_external = Encoding::UTF_8

sigs = []
libs = []
files = []
args = ARGV.dup
until args.empty?
  case (a = args.shift)
  when "--sig" then sigs << args.shift
  when "--lib" then libs << args.shift
  else files << a
  end
end

loader = RBS::EnvironmentLoader.new
libs.each { loader.add(library: _1, version: nil) }
sigs.each { loader.add(path: Pathname(_1)) }
env = RBS::Environment.from_loader(loader).resolve_type_names
definition_builder = RBS::DefinitionBuilder.new(env: env)
factory = Steep::AST::Types::Factory.new(builder: definition_builder)
builder = Steep::Interface::Builder.new(factory, implicitly_returns_nil: true)
subtyping = Steep::Subtyping::Check.new(builder: builder)
constant_resolver = RBS::Resolver::ConstantResolver.new(builder: definition_builder)

def range_s(loc)
  return "-" unless loc
  # A type argument's diagnostic carries an RBS location, which names its lines differently.
  return "#{loc.start_line}:#{loc.start_column}-#{loc.end_line}:#{loc.end_column}" if loc.is_a?(RBS::Location)
  "#{loc.first_line}:#{loc.column}-#{loc.last_line}:#{loc.last_column}"
end

files.each do |file|
  puts "== #{file}"
  text = File.read(file)
  begin
    source = Steep::Source.parse(text, path: Pathname(file), factory: factory)
  rescue Steep::AnnotationParser::SyntaxError, ::Parser::SyntaxError, EncodingError, RuntimeError
    puts "skip"
    next
  end
  typing = Steep::Services::TypeCheckService.type_check(
    source: source, subtyping: subtyping, constant_resolver: constant_resolver, cursor: nil
  )
  typing.errors.each do |error|
    puts "#{range_s(error.location)} #{error.diagnostic_code} #{error.header_line.gsub("\n", "\\n")}"
  end
end
