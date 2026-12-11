# Prints the parser-gem tree Steep builds for each Ruby file, in the form `scarp ruby-dump` prints.
#
#   ruby test/support/ruby_dump.rb FILE...
#
# It parses with Steep's own parser setup (Steep::Source.new_parser), so the tree is exactly the
# one Steep type checks. Offsets are characters, as Parser::Source::Range counts them.

require "steep"

ESCAPES = { 0x22 => '\\"', 0x5c => '\\\\', 0x0a => '\\n', 0x09 => '\\t', 0x0d => '\\r', 0x0c => '\\f',
            0x0b => '\\v', 0x08 => '\\b', 0x07 => '\\a', 0x1b => '\\e' }.freeze

# String#inspect of a binary string, written out so it does not depend on the string's encoding;
# `#` is escaped only where it would start an interpolation. `scarp ruby-dump` prints the same.
def str(bytes)
  b = bytes.b.bytes
  out = +'"'
  b.each_with_index do |c, i|
    out << if (e = ESCAPES[c]) then e
           elsif c == 0x23 && [0x7b, 0x24, 0x40].include?(b[i + 1]) then '\\#'
           elsif c.between?(0x20, 0x7e) then c.chr
           else format('\\x%02X', c)
           end
  end
  out << '"'
end

def range(r)
  r ? "#{r.begin_pos}-#{r.end_pos}" : "nil"
end

def value(v, depth, out)
  pad = "  " * depth
  case v
  when nil then out << "#{pad}nil\n"
  when Parser::AST::Node then node(v, depth, out)
  when Symbol then out << "#{pad}:#{str(v.to_s)}\n"
  when String then out << "#{pad}#{str(v)}\n"
  when Integer then out << "#{pad}int #{v}\n"
  when Float then out << "#{pad}float #{[v].pack("G").unpack1("H*")}\n"
  when Rational then out << "#{pad}rational #{v.numerator}/#{v.denominator}\n"
  when Complex
    out << "#{pad}complex\n"
    value(v.real, depth + 1, out)
    value(v.imaginary, depth + 1, out)
  else raise "unexpected child #{v.inspect}"
  end
end

def node(n, depth, out)
  loc = n.location
  line = "  " * depth + n.type.to_s
  if loc.nil?
    line << " nil"
  else
    line << " #{loc.class.name.split("::").last} @#{range(loc.expression)}"
    fields = loc.instance_variables.map { _1.to_s.delete_prefix("@") } - ["node", "expression"]
    fields.sort.each do |f|
      r = loc.instance_variable_get("@#{f}")
      line << " #{f}=#{range(r)}" if r
    end
  end
  out << line << "\n"
  n.children.each { value(_1, depth + 1, out) }
end

ARGV.each do |path|
  puts "== #{path}" if ARGV.size > 1
  source = File.read(path)
  begin
    # `source=` re-encodes the text by its magic comment, and raises where it cannot.
    buffer = Parser::Source::Buffer.new(path, 1, source: source)
    tree, = Steep::Source.new_parser.parse_with_comments(buffer)
  rescue Parser::SyntaxError, EncodingError
    puts "syntax error"
    next
  end
  out = +""
  tree ? value(tree, 0, out) : out << "nil\n"
  print out
end
