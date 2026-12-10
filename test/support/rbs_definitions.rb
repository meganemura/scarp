# Prints the environment and the definitions the rbs gem builds, in the text
# form that `scarp rbs-definitions` prints (src/rbs/definitions_dump.rs).
#
#   ruby test/support/rbs_definitions.rb [--lib NAME[:VERSION]]... [--sig PATH]... [--errors]
#
# Without --errors it loads core, the libraries and the paths, resolves the
# type names, and prints for every class, module and interface name, sorted:
# its ancestors and the methods, instance variables and class variables of
# each definition. Then type aliases (expanded), class aliases, constants and
# globals.
#
# With --errors it follows the order Steep's signature service uses: add each
# file to the environment (a loading error stops there), validate the type
# parameters, resolve the type names, then build every name each --sig file
# declares, and prints each error the gem raises with its class, location and
# message.

require "rbs"

module RbsDefinitions
  module_function

  def loc(location)
    return "-" unless location
    "#{File.basename(location.buffer.name.to_s)}:#{location.start_line}:#{location.start_column}...#{location.end_line}:#{location.end_column}"
  end

  # Messages hold `Location#to_s`, which starts with the buffer name; the
  # Rust side prints the same message with the file's base name.
  def message(error)
    error.message.gsub(%r{\S*/([^/\s]+\.rbs):}) { "#{$1}:" }
  end

  def ancestor(a)
    case a
    when RBS::Definition::Ancestor::Instance
      src =
        case a.source
        when nil then ""
        when :super then " (super)"
        when RBS::AST::Members::Include then " (include #{loc(a.source.location)})"
        when RBS::AST::Members::Extend then " (extend #{loc(a.source.location)})"
        when RBS::AST::Members::Prepend then " (prepend #{loc(a.source.location)})"
        when RBS::AST::Declarations::Module::Self then " (self #{loc(a.source.location)})"
        else " (#{a.source.class})"
        end
      a.args.empty? ? "#{a.name}#{src}" : "#{a.name}[#{a.args.join(", ")}]#{src}"
    when RBS::Definition::Ancestor::Singleton
      "singleton(#{a.name})"
    end
  end

  def annotations(as)
    as.map { |a| " %a{#{a.string}}" }.join
  end

  def method_lines(out, name, m)
    head = +"  #{name} #{m.accessibility}"
    head << " defined_in=#{m.defined_in} implemented_in=#{m.implemented_in || "-"}"
    head << " super=#{m.super_method ? m.super_method.defined_in : "-"}"
    if m.alias_of
      head << " alias_of=(#{m.alias_of.defs.map { |d| "#{d.defined_in}: #{d.type}" }.join(" | ")})"
    end
    head << " alias_member=#{m.alias_member.old_name}" if m.alias_member
    head << annotations(m.annotations)
    out << head
    m.defs.each do |d|
      out << "    #{d.type} @#{loc(d.member.location)} in=#{d.defined_in} impl=#{d.implemented_in || "-"}#{annotations(d.overload_annotations)}"
    end
  end

  def definition_lines(out, label, defn)
    out << label
    defn.methods.keys.sort.each { |n| method_lines(out, n, defn.methods[n]) }
    defn.instance_variables.keys.sort.each do |n|
      v = defn.instance_variables[n]
      out << "  #{n}: #{v.type} declared_in=#{v.declared_in}"
    end
    defn.class_variables.keys.sort.each do |n|
      v = defn.class_variables[n]
      out << "  #{n}: #{v.type} declared_in=#{v.declared_in}"
    end
  end

  def guard(out, label)
    yield
  rescue RBS::BaseError => e
    out << "#{label} error: #{e.class} #{loc(e.respond_to?(:location) ? e.location : nil)} #{message(e)}"
  rescue StandardError, SystemStackError => e
    # A plain `raise` in the gem, or the recursion of a cyclic superclass
    # chain; the message is the gem's internal wording, so only the class
    # is compared.
    out << "#{label} error: #{e.class}"
  end

  def dump(env)
    builder = RBS::DefinitionBuilder.new(env: env)
    out = []
    names = env.class_decls.keys + env.interface_decls.keys
    names.sort_by(&:to_s).each do |name|
      if name.interface?
        out << "== #{name} interface"
        guard(out, "ancestors") do
          out << "ancestors: #{builder.ancestor_builder.interface_ancestors(name).ancestors.map { ancestor(_1) }.join(", ")}"
        end
        guard(out, "interface") { definition_lines(out, "interface", builder.build_interface(name)) }
      else
        out << "== #{name} #{env.class_decl?(name) ? "class" : "module"}"
        guard(out, "instance ancestors") do
          out << "instance ancestors: #{builder.ancestor_builder.instance_ancestors(name).ancestors.map { ancestor(_1) }.join(", ")}"
        end
        guard(out, "singleton ancestors") do
          out << "singleton ancestors: #{builder.ancestor_builder.singleton_ancestors(name).ancestors.map { ancestor(_1) }.join(", ")}"
        end
        guard(out, "instance") { definition_lines(out, "instance", builder.build_instance(name)) }
        guard(out, "singleton") { definition_lines(out, "singleton", builder.build_singleton(name)) }
      end
    end
    env.type_alias_decls.keys.sort_by(&:to_s).each do |name|
      guard(out, "== #{name} alias") do
        params = env.type_alias_decls[name].decl.type_params.map(&:name)
        out << "== #{name} alias = #{builder.expand_alias2(name, RBS::Types::Variable.build(params))}"
      end
    end
    env.class_alias_decls.keys.sort_by(&:to_s).each do |name|
      out << "== #{name} class alias = #{env.normalize_module_name(name)}"
    end
    env.constant_decls.keys.sort_by(&:to_s).each do |name|
      out << "== #{name} constant: #{env.constant_decls[name].decl.type}"
    end
    env.global_decls.keys.sort.each do |name|
      out << "== #{name} global: #{env.global_decls[name].decl.type}"
    end
    out
  end

  def errors(loader, sig_paths)
    out = []
    env = RBS::Environment.new
    loading_errors = false
    own = []
    loader.each_signature do |source, path, buffer, decls, dirs|
      src = RBS::Source::RBS.new(buffer, dirs, decls)
      own.concat(decls) if source.is_a?(Pathname)
      begin
        env.add_source(src)
      rescue RBS::LoadingError => e
        loading_errors = true
        out << "load error: #{e.class} #{loc(e.decls.fetch(0).location)} #{message(e)}" if e.is_a?(RBS::DuplicatedDeclarationError)
        out << "load error: #{e.class} #{loc(e.decl.location)} #{message(e)}" if e.is_a?(RBS::GenericParameterMismatchError)
      end
    end
    begin
      env.validate_type_params
    rescue RBS::LoadingError => e
      loading_errors = true
      out << "load error: #{e.class} #{loc(e.decl.location)} #{message(e)}"
    end
    return out if loading_errors

    env = env.resolve_type_names
    builder = RBS::DefinitionBuilder.new(env: env)
    ab = builder.ancestor_builder
    names = []
    collect = ->(decl, prefix) do
      case decl
      when RBS::AST::Declarations::Class, RBS::AST::Declarations::Module, RBS::AST::Declarations::Interface, RBS::AST::Declarations::TypeAlias
        name = decl.name.with_prefix(prefix)
        names << name
        if decl.respond_to?(:each_decl)
          decl.each_decl { collect.(_1, name.to_namespace) }
        end
      end
    end
    own.each { collect.(_1, RBS::Namespace.root) }
    names.uniq.each do |name|
      case
      when name.interface?
        guard(out, "#{name} one_interface_ancestors") { ab.one_interface_ancestors(name) }
        guard(out, "#{name} interface_ancestors") { ab.interface_ancestors(name) }
        guard(out, "#{name} build_interface") { builder.build_interface(name) }
      when name.alias?
        guard(out, "#{name} expand_alias") { builder.expand_alias1(name) }
      else
        guard(out, "#{name} one_instance_ancestors") { ab.one_instance_ancestors(name) }
        guard(out, "#{name} one_singleton_ancestors") { ab.one_singleton_ancestors(name) }
        guard(out, "#{name} instance_ancestors") { ab.instance_ancestors(name) }
        guard(out, "#{name} singleton_ancestors") { ab.singleton_ancestors(name) }
        guard(out, "#{name} build_instance") { builder.build_instance(name) }
        guard(out, "#{name} build_singleton") { builder.build_singleton(name) }
      end
    end
    out
  end
end

libs = []
sigs = []
mode = :definitions
args = ARGV.dup
until args.empty?
  case (a = args.shift)
  when "--lib" then libs << args.shift
  when "--sig" then sigs << args.shift
  when "--errors" then mode = :errors
  else abort "unknown argument: #{a}"
  end
end

loader = RBS::EnvironmentLoader.new
libs.each do |lib|
  name, version = lib.split(":", 2)
  loader.add(library: name, version: version)
end
sigs.each { |path| loader.add(path: Pathname(path)) }

lines =
  if mode == :errors
    RbsDefinitions.errors(loader, sigs)
  else
    RbsDefinitions.dump(RBS::Environment.from_loader(loader).resolve_type_names)
  end
puts lines
