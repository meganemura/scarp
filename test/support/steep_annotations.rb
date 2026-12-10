# Prints what Steep's Source makes of each Ruby file's comments, in the form `scarp
# steep-annotations` prints: the type comment nodes `insert_type_node` puts in the tree, the
# annotations each node gets, and the steep:ignore comments.
#
#   bundle exec ruby test/support/steep_annotations.rb FILE...
#
# Types are printed as the factory builds them from the written text; offsets are characters.

require "steep"

loader = RBS::EnvironmentLoader.new
env = RBS::Environment.from_loader(loader).resolve_type_names
builder = RBS::DefinitionBuilder.new(env: env)
factory = Steep::AST::Types::Factory.new(builder: builder)

def range(r)
  r ? "#{r.begin_pos}-#{r.end_pos}" : "nil"
end

def loc(l)
  "#{l.start_pos}-#{l.end_pos}"
end

def annotation(a)
  head =
    case a
    when Steep::AST::Annotation::Named
      "#{a.class.name.split("::").last} #{a.name} : #{a.type}"
    when Steep::AST::Annotation::Typed
      "#{a.class.name.split("::").last} #{a.type}"
    when Steep::AST::Annotation::Implements
      "Implements #{a.name.name} [#{a.name.args.join(", ")}]"
    when Steep::AST::Annotation::Dynamic
      "Dynamic #{a.names.map { "#{_1.name}:#{_1.kind}" }.join(" ")}"
    end
  "#{head} @#{loc(a.location)} line=#{a.line}"
end

def walk(node, source, out, depth)
  return unless node.is_a?(Parser::AST::Node)
  pad = "  " * depth
  if node.type == :assertion || node.type == :tapp
    c = node.children[1]
    out << "#{pad}#{node.type} @#{range(node.location.expression)} comment=#{loc(c.location)} type=#{c.type_str.inspect}\n"
  end
  if (annots = source.mapping[node])
    out << "#{pad}#{node.type} @#{range(node.location.expression)}\n"
    annots.each { out << "#{pad}  #{annotation(_1)}\n" }
  end
  node.children.each { walk(_1, source, out, depth + 1) }
end

ARGV.each do |path|
  puts "== #{path}" if ARGV.size > 1
  text = File.read(path, encoding: "UTF-8")
  out = +""
  begin
    source = Steep::Source.parse(text, path: Pathname(path), factory: factory)
    if source.node
      walk(source.node, source, out, 0)
    elsif (annots = source.mapping[nil])
      out << "nil\n"
      annots.each { out << "  #{annotation(_1)}\n" }
    end
    source.ignores.each do |i|
      case i
      when Steep::AST::Ignore::IgnoreStart then out << "ignore start @#{loc(i.location)} line=#{i.line}\n"
      when Steep::AST::Ignore::IgnoreEnd then out << "ignore end @#{loc(i.location)} line=#{i.line}\n"
      when Steep::AST::Ignore::IgnoreLine
        d = i.ignored_diagnostics
        out << "ignore line @#{loc(i.location)} line=#{i.line} #{d == :all ? "all" : d.join(",")}\n"
      end
    end
  rescue Steep::AnnotationParser::SyntaxError => e
    out << "annotation syntax error: #{e.message} @#{loc(e.location)}\n"
  rescue Parser::SyntaxError
    out << "syntax error\n"
  rescue RuntimeError
    out << "runtime error\n"
  end
  print out
end
