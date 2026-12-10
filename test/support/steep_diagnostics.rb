# Builds Steep's Ruby diagnostics from small cases and prints each one's code, message, and
# range, in the form `scarp steep-diagnostics` prints (src/diagnostic/debug.rs).
#
#   bundle exec ruby test/support/steep_diagnostics.rb SIGNATURE CASES
#
# The environment holds SIGNATURE alone. Each line of CASES is TAB-separated: the diagnostic's
# class name, a Ruby snippet (`\n` for a newline), the node it is reported on as `type#n` (the
# n-th node of that type in the tree, parents first), then `key=value` arguments:
#   t1, t2   types; a diagnostic with a subtyping result gets the result of `t2 <: t1`
#   mt       a method type; mts, method types separated by ` || `
#   name     a name (a type name where the diagnostic takes one); method, var, kind, message
# Offsets are characters, and the snippets are ASCII.

require "steep"
require "tmpdir"

D = Steep::Diagnostic::Ruby

def find_node(node, type, n, seen = [0])
  return nil unless node.is_a?(Parser::AST::Node)
  if node.type.to_s == type
    return node if seen[0] == n
    seen[0] += 1
  end
  node.children.each do |c|
    if (r = find_node(c, type, n, seen))
      return r
    end
  end
  nil
end

def unescape(s)
  s.gsub(/\\(.)/) { $1 == "n" ? "\n" : ($1 == "t" ? "\t" : $1) }
end

def run(fields, factory, builder)
  code, src, selector, *rest = fields
  opts = rest.to_h { _1.split("=", 2) }
  type = ->(s) { factory.type(RBS::Parser.parse_type(s)) }
  method_type = ->(s) { factory.method_type(RBS::Parser.parse_method_type(s)) }
  t1 = opts["t1"] && type[opts["t1"]]
  t2 = opts["t2"] && type[opts["t2"]]
  mt = opts["mt"] && method_type[opts["mt"]]
  result = nil
  relation = nil
  if t1 && t2
    relation = Steep::Subtyping::Relation.new(sub_type: t2, super_type: t1)
    checker = Steep::Subtyping::Check.new(builder: builder)
    result = checker.check(
      relation,
      self_type: Steep::AST::Types::Self.instance,
      instance_type: Steep::AST::Types::Instance.instance,
      class_type: Steep::AST::Types::Class.instance,
      constraints: Steep::Subtyping::Constraints.empty
    )
  end
  buffer = Parser::Source::Buffer.new("a.rb", 1, source: unescape(src))
  tree = Steep::Source.new_parser.parse(buffer)
  ty, n = selector.split("#")
  node = find_node(tree, ty, n.to_i) or raise "no #{selector} in #{src}"
  name = opts["name"]
  type_name = name && RBS::TypeName.parse(name)
  param = Struct.new(:node).new(node)
  diag =
    case code
    when "IncompatibleAssignment" then D::IncompatibleAssignment.new(node: node, lhs_type: t1, rhs_type: t2, result: result)
    when "UnexpectedPositionalArgument" then D::UnexpectedPositionalArgument.new(node: node, params: nil)
    when "InsufficientPositionalArguments" then D::InsufficientPositionalArguments.new(node: node, params: nil)
    when "UnexpectedKeywordArgument" then D::UnexpectedKeywordArgument.new(node: node, params: nil)
    when "InsufficientKeywordArguments"
      D::InsufficientKeywordArguments.new(node: node, params: nil, missing_keywords: name.split(",").map(&:to_sym))
    when "UnresolvedOverloading"
      D::UnresolvedOverloading.new(node: node, receiver_type: t1, method_name: opts["method"].to_sym,
                                   method_types: opts["mts"].split(" || ").map(&method_type))
    when "ArgumentTypeMismatch" then D::ArgumentTypeMismatch.new(node: node, expected: t1, actual: t2, result: result)
    when "NoMethod" then D::NoMethod.new(node: node, type: t1, method: opts["method"].to_sym)
    when "ReturnTypeMismatch" then D::ReturnTypeMismatch.new(node: node, expected: t1, actual: t2, result: result)
    when "SetterReturnTypeMismatch"
      D::SetterReturnTypeMismatch.new(node: node, method_name: opts["method"].to_sym, expected: t1, actual: t2, result: result)
    when "UnexpectedBlockGiven" then D::UnexpectedBlockGiven.new(node: node, method_type: mt)
    when "RequiredBlockMissing" then D::RequiredBlockMissing.new(node: node, method_type: mt)
    when "BlockTypeMismatch" then D::BlockTypeMismatch.new(node: node, expected: t1, actual: t2, result: result)
    when "BlockBodyTypeMismatch" then D::BlockBodyTypeMismatch.new(node: node, expected: t1, actual: t2, result: result)
    when "BreakTypeMismatch" then D::BreakTypeMismatch.new(node: node, expected: t1, actual: t2, result: result)
    when "ImplicitBreakValueMismatch" then D::ImplicitBreakValueMismatch.new(node: node, jump_type: t1, result: result)
    when "UnexpectedJump" then D::UnexpectedJump.new(node: node)
    when "UnexpectedJumpValue" then D::UnexpectedJumpValue.new(node: node)
    when "ClassModuleMismatch" then D::ClassModuleMismatch.new(node: node, name: type_name)
    when "MethodArityMismatch" then D::MethodArityMismatch.new(node: node, method_type: mt)
    when "MethodParameterMismatch" then D::MethodParameterMismatch.new(method_param: param, method_type: mt)
    when "DifferentMethodParameterKind" then D::DifferentMethodParameterKind.new(method_param: param, method_type: mt)
    when "MethodReturnTypeAnnotationMismatch"
      D::MethodReturnTypeAnnotationMismatch.new(node: node, method_type: t1, annotation_type: t2, result: result)
    when "MethodBodyTypeMismatch" then D::MethodBodyTypeMismatch.new(node: node, expected: t1, actual: t2, result: result)
    when "SetterBodyTypeMismatch"
      D::SetterBodyTypeMismatch.new(node: node, expected: t1, actual: t2, result: result, method_name: opts["method"].to_sym)
    when "UnexpectedYield" then D::UnexpectedYield.new(node: node)
    when "UnexpectedSuper" then D::UnexpectedSuper.new(node: node, method: opts["method"]&.to_sym)
    when "MethodDefinitionMissing"
      D::MethodDefinitionMissing.new(node: node, module_name: type_name, kind: opts["kind"].to_sym, missing_method: opts["method"].to_sym)
    when "UnexpectedDynamicMethod"
      D::UnexpectedDynamicMethod.new(node: node, module_name: type_name, method_name: opts["method"].to_sym)
    when "UnknownConstant"
      d = D::UnknownConstant.new(node: node, name: type_name)
      case opts["kind"]
      when "class" then d.class!
      when "module" then d.module!
      else d
      end
    when "UnknownInstanceVariable" then D::UnknownInstanceVariable.new(node: node, name: name.to_sym)
    when "UnknownGlobalVariable" then D::UnknownGlobalVariable.new(node: node, name: name.to_sym)
    when "FallbackAny" then D::FallbackAny.new(node: node)
    when "UnsatisfiableConstraint"
      D::UnsatisfiableConstraint.new(node: node, method_type: mt, var: opts["var"].to_sym, sub_type: t2, super_type: t1, result: result)
    when "IncompatibleAnnotation"
      D::IncompatibleAnnotation.new(node: node, var_name: opts["var"].to_sym, result: result, relation: relation)
    when "UnreachableBranch" then D::UnreachableBranch.new(node: node)
    when "UnreachableValueBranch" then D::UnreachableValueBranch.new(node: node, type: t1)
    when "ProcTypeExpected" then D::ProcTypeExpected.new(node: node, type: t1)
    when "MultipleAssignmentConversionError"
      D::MultipleAssignmentConversionError.new(node: node, original_type: t1, returned_type: t2)
    when "UnsupportedSyntax" then D::UnsupportedSyntax.new(node: node, message: opts["message"])
    when "FalseAssertion" then D::FalseAssertion.new(node: node, assertion_type: t1, node_type: t2)
    when "InsufficientTypeArgument" then D::InsufficientTypeArgument.new(node: node, type_args: [t1, t2].compact, method_type: mt)
    when "ProcHintIgnored" then D::ProcHintIgnored.new(hint_type: t1, node: node)
    when "UnannotatedEmptyCollection" then D::UnannotatedEmptyCollection.new(node: node)
    when "UnknownRecordKey" then D::UnknownRecordKey.new(key: t1.value, node: node)
    when "UndeclaredMethodDefinition"
      D::UndeclaredMethodDefinition.new(method_name: opts["method"].to_sym, type_name: type_name, node: node)
    when "MethodDefinitionInUndeclaredModule"
      D::MethodDefinitionInUndeclaredModule.new(method_name: opts["method"].to_sym, node: node)
    when "DeprecatedReference"
      D::DeprecatedReference.new(node: node, location: node.location.expression, message: opts["message"])
    else raise "unknown code #{code}"
    end
  loc = diag.location
  range = loc ? "#{loc.begin_pos}-#{loc.end_pos}" : "nil"
  "#{diag.diagnostic_code} @#{range} #{diag.full_message.inspect}"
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
    next if l.empty? || l.start_with?("#")
    puts run(l.split("\t", -1), factory, builder)
  end
end
