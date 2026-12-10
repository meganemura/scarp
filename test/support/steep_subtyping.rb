# Prints what Steep 2.1.0's subtyping check answers for relations between
# types, in the text form that `scarp steep-subtyping` prints
# (src/types/debug.rs). Run with the Steep and rbs gems of the Gemfile:
#
#   ruby test/support/steep_subtyping.rb SIGNATURE CASES
#
# The environment holds SIGNATURE alone, without the core signatures, as
# Steep's own subtyping tests build it. Each line of CASES is TAB-separated:
# the subtype, the supertype, then any of `unknowns=A,B`, `vars=A,B` (type
# variables the two types may name), `bounds=A:T,B:` (upper bounds in scope;
# an empty bound binds the variable without one), and `self=T`,
# `instance=T`, `class=T` (default `self`, `instance`, `class`).
#
# Each answer line is the result's class, whether it holds, the failure
# path (each node's class and relation), the failure's error, and the
# constraints after the check.

require "steep"
require "tmpdir"

module SteepSubtyping
  module_function

  def node(r) = "#{r.class.name.split("::").last}[#{r.relation}]"

  def line(checker, factory, fields)
    sub, sup, *opts = fields
    opts = opts.to_h { _1.split("=", 2) }
    vars = (opts["vars"] || "").split(",").map(&:to_sym)
    unknowns = (opts["unknowns"] || "").split(",").map(&:to_sym)
    vars += unknowns
    type = ->(s) { factory.type(RBS::Parser.parse_type(s, variables: vars)) }
    bounds = (opts["bounds"] || "").split(",").to_h do |b|
      n, t = b.split(":", 2)
      [n.to_sym, t.empty? ? nil : type[t]]
    end
    constraints = Steep::Subtyping::Constraints.new(unknowns: unknowns)
    relation = Steep::Subtyping::Relation.new(sub_type: type[sub], super_type: type[sup])
    result = checker.push_variable_bounds(bounds) do
      checker.check(
        relation,
        self_type: type[opts["self"] || "self"],
        instance_type: type[opts["instance"] || "instance"],
        class_type: type[opts["class"] || "class"],
        constraints: constraints
      )
    end
    out = "#{result.class.name.split("::").last} success=#{result.success?}"
    if (path = result.failure_path)
      out << " path=#{path.map { node(_1) }.join(" > ")}"
      last = path.first
      if last.is_a?(Steep::Subtyping::Result::Failure)
        out << " error=#{last.error.class.name.split("::").last}: #{last.error.message}"
      end
    end
    out << " constraints=#{constraints}" unless unknowns.empty?
    out
  end
end

signature = File.read(ARGV.fetch(0))
Dir.mktmpdir do |dir|
  File.write(File.join(dir, "fixture.rbs"), signature)
  loader = RBS::EnvironmentLoader.new(core_root: nil)
  loader.add(path: Pathname(dir))
  env = RBS::Environment.new
  loader.load(env: env)
  env = env.resolve_type_names
  factory = Steep::AST::Types::Factory.new(builder: RBS::DefinitionBuilder.new(env: env))
  builder = Steep::Interface::Builder.new(factory, implicitly_returns_nil: true)
  File.foreach(ARGV.fetch(1), chomp: true) do |l|
    next if l.empty?
    checker = Steep::Subtyping::Check.new(builder: builder)
    puts SteepSubtyping.line(checker, factory, l.split("\t", -1))
  end
end
