# Prints what Steep 2.2.0's type layer makes of RBS types and method types,
# in the text form that `scarp steep-types` prints (src/types/debug.rs).
# Run with the Steep and rbs gems of the Gemfile:
#
#   ruby test/support/steep_types.rb CASES
#
# Each line of CASES is TAB-separated fields, each escaped with `\\`, `\n`,
# and `\t`. The first field is the kind, the second the type variables in
# scope (comma-separated):
#
#   type    VARS  TYPE                  the type, its level, free variables
#   method  VARS  METHOD_TYPE           the method type and its free variables
#   union   VARS  TYPE...               Union.build of the types
#   inter   VARS  TYPE...               Intersection.build of the types
#   subst   VARS  TYPE  NAME=TYPE...    TYPE.subst; NAME may be self, instance, class
#   msubst  VARS  METHOD_TYPE  NAME=TYPE...
#
# Steep's factory runs on an environment of the rbs gem's core signatures,
# so a class with default type arguments gets them filled in.

require "steep"

module SteepTypes
  module_function

  def unescape(s) = s.gsub(/\\(.)/) { {"n" => "\n", "t" => "\t"}.fetch($1, $1) }

  def fvs(set)
    set.map do |v|
      case v
      when Symbol then v.to_s
      when Steep::AST::Types::Self then "self"
      when Steep::AST::Types::Instance then "instance"
      when Steep::AST::Types::Class then "class"
      end
    end.sort.join(",")
  end

  def substitution(factory, vars, pairs)
    names = []
    types = []
    special = {}
    pairs.each do |pair|
      name, src = pair.split("=", 2)
      type = factory.type(RBS::Parser.parse_type(src, variables: vars))
      case name
      when "self" then special[:self_type] = type
      when "instance" then special[:instance_type] = type
      when "class" then special[:module_type] = type
      else
        names << name.to_sym
        types << type
      end
    end
    Steep::Interface::Substitution.build(names, types, **special)
  end

  def line(factory, fields)
    kind, vars, *rest = fields
    vars = vars.split(",").map(&:to_sym)
    type = ->(s) { factory.type(RBS::Parser.parse_type(s, variables: vars)) }
    method = ->(s) { factory.method_type(RBS::Parser.parse_method_type(s, variables: vars)) }
    case kind
    when "type"
      t = type[rest[0]]
      back = begin
        factory.type(factory.type_1(t)) == t
      rescue RuntimeError
        "raise"
      end
      "#{t} | level=#{t.level.inspect} | fv=#{fvs(t.free_variables)} | back=#{back}"
    when "method"
      m = method[rest[0]]
      "#{m} | fv=#{fvs(m.free_variables)}"
    when "union"
      Steep::AST::Types::Union.build(types: rest.map(&type)).to_s
    when "inter"
      Steep::AST::Types::Intersection.build(types: rest.map(&type)).to_s
    when "subst"
      type[rest[0]].subst(substitution(factory, vars, rest.drop(1))).to_s
    when "msubst"
      method[rest[0]].subst(substitution(factory, vars, rest.drop(1))).to_s
    else
      raise "unknown kind #{kind}"
    end
  rescue RBS::ParsingError
    "error: parse"
  end
end

env = RBS::Environment.from_loader(RBS::EnvironmentLoader.new).resolve_type_names
# The cases write relative names, which the plain factory of 2.2 reads as untyped.
factory = Steep::AST::Types::Factory.new(builder: RBS::DefinitionBuilder.new(env: env)).for_unresolved_type_names

File.foreach(ARGV.fetch(0), chomp: true) do |l|
  next if l.empty?
  puts SteepTypes.line(factory, l.split("\t", -1).map { SteepTypes.unescape(_1) })
end
