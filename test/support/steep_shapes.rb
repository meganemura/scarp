# Prints the shapes Steep 2.1.0's Interface::Builder builds, in the text
# form that `scarp steep-shapes` prints (src/interface/debug.rs). Run with
# the Steep and rbs gems of the Gemfile:
#
#   ruby test/support/steep_shapes.rb [--sig PATH]... [--cases FILE]
#
# The environment holds the core signatures of the rbs gem and each PATH.
# The corpus comes first: every class and module, sorted by name, as an
# instance type whose arguments are the parameters' upper bounds or
# `untyped`, then as a singleton type; then every interface the same way.
# Each of these is built with `self` as the type. Then each line of FILE:
# a type, then TAB-separated `vars=A,B` (type variables it may name),
# `bounds=A:T,B:` (upper bounds in scope), and `self=T`, `instance=T`,
# `class=T` for the config.
#
# Each type prints `== TYPE`, then `none` when there is no shape (Steep
# returns nil or raises), or the shape's type and privacy, then each method
# that has a method type with its privacy, and each overload indented.

require "steep"

module SteepShapes
  module_function

  def lines(builder, type, config)
    shape =
      begin
        builder.shape(type, config)
      rescue StandardError
        nil
      end
    return "none\n" unless shape
    out = +"type=#{shape.type} private=#{shape.private?}\n"
    shape.methods.each do |name, entry|
      out << "#{name} private=#{entry.private_method?}\n"
      entry.method_types.each { out << "  #{_1}\n" }
    end
    out
  end

  def default_config(type)
    fvs = type.free_variables
    special = [Steep::AST::Types::Self.instance, Steep::AST::Types::Instance.instance, Steep::AST::Types::Class.instance]
    self_type = special.any? { fvs.include?(_1) } ? nil : type
    Steep::Interface::Builder::Config.new(self_type: self_type, variable_bounds: {})
  end

  def fill(factory, params)
    params.map { |p| p.upper_bound ? factory.type(p.upper_bound) : Steep::AST::Types::Any.instance }
  end

  def case_lines(builder, factory, line)
    type_s, *opts = line.split("\t", -1)
    opts = opts.to_h { _1.split("=", 2) }
    vars = (opts["vars"] || "").split(",").map(&:to_sym)
    type = ->(s) { factory.type(RBS::Parser.parse_type(s, variables: vars)) }
    target = type[type_s]
    bounds = (opts["bounds"] || "").split(",").to_h do |b|
      n, t = b.split(":", 2)
      [n.to_sym, t.empty? ? nil : type[t]]
    end
    config = Steep::Interface::Builder::Config.new(
      self_type: opts["self"] ? type[opts["self"]] : default_config(target).self_type,
      instance_type: opts["instance"] && type[opts["instance"]],
      class_type: opts["class"] && type[opts["class"]],
      variable_bounds: bounds
    )
    lines(builder, target, config)
  end
end

sigs = []
cases = nil
args = ARGV.dup
until args.empty?
  case args.shift
  when "--sig" then sigs << args.shift
  when "--cases" then cases = args.shift
  else abort "usage: ruby test/support/steep_shapes.rb [--sig PATH]... [--cases FILE]"
  end
end

loader = RBS::EnvironmentLoader.new
sigs.each { loader.add(path: Pathname(_1)) }
env = RBS::Environment.new
loader.load(env: env)
env = env.resolve_type_names
factory = Steep::AST::Types::Factory.new(builder: RBS::DefinitionBuilder.new(env: env))
builder = Steep::Interface::Builder.new(factory, implicitly_returns_nil: true)

out = $stdout
env.class_decls.keys.sort_by(&:to_s).each do |name|
  params = env.class_decls.fetch(name).type_params
  type = Steep::AST::Types::Name::Instance.new(name: name, args: SteepShapes.fill(factory, params))
  out << "== #{type}\n" << SteepShapes.lines(builder, type, SteepShapes.default_config(type))
  type = Steep::AST::Types::Name::Singleton.new(name: name)
  out << "== #{type}\n" << SteepShapes.lines(builder, type, SteepShapes.default_config(type))
end
env.interface_decls.keys.sort_by(&:to_s).each do |name|
  params = env.interface_decls.fetch(name).decl.type_params
  type = Steep::AST::Types::Name::Interface.new(name: name, args: SteepShapes.fill(factory, params))
  out << "== #{type}\n" << SteepShapes.lines(builder, type, SteepShapes.default_config(type))
end
if cases
  File.foreach(cases, chomp: true) do |l|
    next if l.empty?
    out << "== #{l}\n" << SteepShapes.case_lines(builder, factory, l)
  end
end
