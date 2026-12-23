# Prints an RBS file's tree as the rbs gem reads it, in the text form that
# `scarp rbs-dump` prints (src/rbs/dump.rs). Run with the rbs gem the
# compared Steep uses: `ruby test/support/rbs_dump.rb FILE...`.

require "rbs"

module RbsDump
  module_function

  def q(s) = s.to_s.inspect.gsub(/\\#([{$@])/, "#\\1")

  def l(loc) = loc ? "@#{loc.start_pos}-#{loc.end_pos}" : "@?"

  def lit(v)
    case v
    when Integer then "(int #{v})"
    when String then "(str #{q(v)})"
    when Symbol then "(sym #{q(v)})"
    when true, false then "(bool #{v})"
    end
  end

  def tys(ts) = ts.map { ty(_1) }.join(" ")

  def ty(t)
    body =
      case t
      when RBS::Types::Bases::Bool then "bool"
      when RBS::Types::Bases::Bottom then "bot"
      when RBS::Types::Bases::Class then "class"
      when RBS::Types::Bases::Instance then "instance"
      when RBS::Types::Bases::Nil then "nil"
      when RBS::Types::Bases::Self then "self"
      when RBS::Types::Bases::Top then "top"
      when RBS::Types::Bases::Void then "void"
      when RBS::Types::Bases::Any then t.to_s
      when RBS::Types::Literal
        # The parser keeps an integer's spelling; the gem turns it into an Integer.
        "(lit #{lit(t.literal)})"
      when RBS::Types::Variable then "(var #{t.name})"
      when RBS::Types::ClassInstance then "(inst #{t.name} [#{tys(t.args)}])"
      when RBS::Types::Interface then "(iface #{t.name} [#{tys(t.args)}])"
      when RBS::Types::Alias then "(alias #{t.name} [#{tys(t.args)}])"
      when RBS::Types::ClassSingleton then "(singleton #{t.name} [#{tys(t.args)}])"
      when RBS::Types::Tuple then "(tuple #{tys(t.types)})"
      when RBS::Types::Union then "(union #{tys(t.types)})"
      when RBS::Types::Intersection then "(inter #{tys(t.types)})"
      when RBS::Types::Optional then "(opt #{ty(t.type)})"
      when RBS::Types::Record
        "(record #{t.all_fields.map { |k, (ft, req)| "(#{lit(k)} #{req} #{ty(ft)})" }.join(" ")})"
      when RBS::Types::Proc
        "(proc #{func(t.type)} #{t.block ? block(t.block) : "-"} #{t.self_type ? ty(t.self_type) : "-"})"
      else
        raise "unknown type #{t.class}"
      end
    "#{body}#{l(t.location)}"
  end

  def param(p) = "(param #{ty(p.type)} #{p.name || "-"})"

  def params(ps) = ps.map { param(_1) }.join(" ")

  def kws(h) = h.map { |k, p| "(#{k} #{param(p)})" }.join(" ")

  def func(f)
    case f
    when RBS::Types::UntypedFunction
      "(untyped-fn -> #{ty(f.return_type)})"
    else
      "(fn (req #{params(f.required_positionals)}) (opt #{params(f.optional_positionals)}) " \
        "(rest #{f.rest_positionals ? param(f.rest_positionals) : "-"}) (trail #{params(f.trailing_positionals)}) " \
        "(reqkw #{kws(f.required_keywords)}) (optkw #{kws(f.optional_keywords)}) " \
        "(restkw #{f.rest_keywords ? param(f.rest_keywords) : "-"}) -> #{ty(f.return_type)})"
    end
  end

  def block(b) = "(block #{b.required} #{func(b.type)} #{b.self_type ? ty(b.self_type) : "-"})"

  def variance(v) = { invariant: "Invariant", covariant: "Covariant", contravariant: "Contravariant" }.fetch(v)

  def type_params(ps)
    "[" + ps.map { |p|
      "(#{p.name} #{variance(p.variance)} #{p.unchecked?} #{p.upper_bound_type ? ty(p.upper_bound_type) : "-"} " \
        "#{p.lower_bound_type ? ty(p.lower_bound_type) : "-"} #{p.default_type ? ty(p.default_type) : "-"})"
    }.join(" ") + "]"
  end

  def method_type(m) = "(mt #{type_params(m.type_params)} #{func(m.type)} #{m.block ? block(m.block) : "-"})#{l(m.location)}"

  def anns(a) = "[" + a.map { q(_1.string) }.join(" ") + "]"

  def comment(c) = c ? q(c.string) : "-"

  def kind(k) = { instance: "Instance", singleton: "Singleton", singleton_instance: "SingletonInstance" }.fetch(k)

  def vis(v) = { nil => "Unspecified", public: "Public", private: "Private" }.fetch(v)

  def member(m, depth)
    ind = "  " * depth
    case m
    when RBS::AST::Members::MethodDefinition
      ov = m.overloads.map { "(#{anns(_1.annotations)} #{method_type(_1.method_type)})" }.join(" ")
      "#{ind}(def #{m.name} #{kind(m.kind)} #{vis(m.visibility)} #{m.overloading?} #{anns(m.annotations)} #{comment(m.comment)} [#{ov}])#{l(m.location)}"
    when RBS::AST::Members::InstanceVariable
      "#{ind}(ivar #{m.name} #{ty(m.type)} #{comment(m.comment)})#{l(m.location)}"
    when RBS::AST::Members::ClassInstanceVariable
      "#{ind}(civar #{m.name} #{ty(m.type)} #{comment(m.comment)})#{l(m.location)}"
    when RBS::AST::Members::ClassVariable
      "#{ind}(cvar #{m.name} #{ty(m.type)} #{comment(m.comment)})#{l(m.location)}"
    when RBS::AST::Members::Include, RBS::AST::Members::Extend, RBS::AST::Members::Prepend
      k = m.class.name.split("::").last
      "#{ind}(#{k} #{m.name} [#{tys(m.args)}] #{anns(m.annotations)} #{comment(m.comment)})#{l(m.location)}"
    when RBS::AST::Members::AttrReader, RBS::AST::Members::AttrWriter, RBS::AST::Members::AttrAccessor
      a = { RBS::AST::Members::AttrReader => "Reader", RBS::AST::Members::AttrWriter => "Writer", RBS::AST::Members::AttrAccessor => "Accessor" }.fetch(m.class)
      iv = m.ivar_name.nil? ? "-" : m.ivar_name == false ? "false" : m.ivar_name.to_s
      "#{ind}(attr #{a} #{m.name} #{ty(m.type)} #{iv} #{kind(m.kind)} #{vis(m.visibility)} #{anns(m.annotations)} #{comment(m.comment)})#{l(m.location)}"
    when RBS::AST::Members::Public then "#{ind}(public)#{l(m.location)}"
    when RBS::AST::Members::Private then "#{ind}(private)#{l(m.location)}"
    when RBS::AST::Members::Alias
      "#{ind}(alias #{m.new_name} #{m.old_name} #{kind(m.kind)} #{anns(m.annotations)} #{comment(m.comment)})#{l(m.location)}"
    else
      decl(m, depth)
    end
  end

  def members(ms, depth) = ms.map { "\n" + member(_1, depth) }.join

  def decl(d, depth)
    ind = "  " * depth
    case d
    when RBS::AST::Declarations::Class
      sup = d.super_class ? "(#{d.super_class.name} [#{tys(d.super_class.args)}])" : "-"
      "#{ind}(class #{d.name} #{type_params(d.type_params)} #{sup} #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}#{members(d.members, depth + 1)}"
    when RBS::AST::Declarations::Module
      st = d.self_types.map do |s|
        if s.is_a?(RBS::AST::Declarations::Module::SingletonSelf)
          "(singleton #{s.name})#{l(s.location)}"
        else
          "(#{s.name} [#{tys(s.args)}])"
        end
      end.join(" ")
      "#{ind}(module #{d.name} #{type_params(d.type_params)} [#{st}] #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}#{members(d.members, depth + 1)}"
    when RBS::AST::Declarations::Interface
      "#{ind}(interface #{d.name} #{type_params(d.type_params)} #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}#{members(d.members, depth + 1)}"
    when RBS::AST::Declarations::TypeAlias
      "#{ind}(type #{d.name} #{type_params(d.type_params)} #{ty(d.type)} #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}"
    when RBS::AST::Declarations::Constant
      "#{ind}(const #{d.name} #{ty(d.type)} #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}"
    when RBS::AST::Declarations::Global
      "#{ind}(global #{d.name} #{ty(d.type)} #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}"
    when RBS::AST::Declarations::ClassAlias
      "#{ind}(class-alias #{d.new_name} #{d.old_name} #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}"
    when RBS::AST::Declarations::ModuleAlias
      "#{ind}(module-alias #{d.new_name} #{d.old_name} #{anns(d.annotations)} #{comment(d.comment)})#{l(d.location)}"
    else
      raise "unknown decl #{d.class}"
    end
  end

  def clause(c)
    case c
    when RBS::AST::Directives::Use::SingleClause then "(#{c.type_name} #{c.new_name || "-"})"
    when RBS::AST::Directives::Use::WildcardClause then "(#{c.namespace}*)"
    end
  end

  def signature(src)
    _, dirs, decls = RBS::Parser.parse_signature(RBS::Buffer.new(name: "a.rbs", content: src))
    out = +""
dirs.each do |dir|
  case dir
  when RBS::AST::Directives::ResolveTypeNames then out << "(resolve-type-names #{dir.value})\n"
  else out << "(use #{dir.clauses.map { |c| clause(c) }.join(" ")})\n"
  end
end
    decls.each { out << decl(_1, 0) << "\n" }
    out
  end
end

if $PROGRAM_NAME == __FILE__
  ARGV.each do |path|
    puts "== #{path}" if ARGV.size > 1
    print RbsDump.signature(File.read(path, encoding: "UTF-8"))
  rescue RBS::ParsingError => e
    puts "(error #{RbsDump.q(e.error_message)} #{e.token_type})#{RbsDump.l(e.location)}"
  end
end
