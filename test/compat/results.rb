# Compare the JSON values with Steep's finished typing on one shop.
# The fixture names the owners so this test needs no second name resolver.
require "steep"
require "tmpdir"
require "json"
require "open3"

binary = File.expand_path(ARGV.fetch(0, "target/debug/scarp"))
Dir.mktmpdir do |dir|
  Dir.chdir(dir) do
    File.write("Steepfile", <<~RUBY)
      target :shop do
        check "shop.rb"
        signature "shop.rbs"
      end
    RUBY
    File.write("shop.rbs", <<~RBS)
      class Shop
        @count: Integer
        def total: (bool) -> untyped
        def empty: () -> untyped
        def self.name_of_shop: () -> untyped
        def memo: () -> untyped
        def list: (untyped) -> untyped
        def pick: (untyped) -> untyped
        def pair: (untyped) -> untyped
        def same: (untyped) -> untyped
        def differ: (untyped) -> untyped
        def keyed: (untyped) -> untyped
        def given: (untyped) -> untyped
        def yields: (Integer) { () -> void } -> String | (String) -> Integer
        def find: (Integer) -> String | (String) -> String
        def look: (Integer) -> Integer | (String) -> String
        def by: (id: Integer) -> String | (name: String) -> Integer
        def tally: (untyped) -> untyped
        def hashed: (untyped) -> untyped
        def hash_read: (untyped) -> untyped
        def symbols: (untyped) -> untyped
        def branched: (untyped) -> untyped
        def memoed: (untyped, bool) -> untyped
        def tapped: (untyped) -> untyped
        def passed: (untyped) -> untyped
        def listed: (untyped) -> untyped
        def counted: (untyped) -> untyped
        def pass: [T] (T) -> T
        def count: (untyped) -> Integer
      end
    RBS
    File.write("shop.rb", <<~RUBY)
      class Shop
        @open = true
        def total(flag)
          @count = 1
          -> { return 9 }
          1.times { return "sale" if flag }
          @count += 2
          @memo ||= "sale"
          @price, @title = [3, "hat"]
          return if flag
          return @count if flag
          "shop"
        end
        def empty
        end
        def self.name_of_shop
          return "shop"
        end
        def memo
          @memo ||= "sale"
        end
        def list(item)
          return Array(item) if item
          @list = Array(item)
        end
        def pick(item)
          if item
            item.size
          end
        end
        def pair(item)
          return item, 1 if item
          return 2, 3
        end
        def same(item)
          find(item)
        end
        def differ(item)
          look(item)
        end
        def keyed(item)
          by(id: item)
        end
        def given(item)
          yields(item) { 1 }
        end
        def missing
          1
        end
        def tally(items)
          sum = 0
          [1, 2].each { |n| sum += n }
          label = "x"
          items.each { |item| label = item }
          rest = nil
          rest ||= sum
          first, = items
          [sum, label, rest, first]
        end
        def hashed(item)
          @hashed = { "a" => 1, "b" => item }
        end
        def hash_read(item)
          { "a" => 1, **item }["a"]
        end
        def symbols(item)
          @symbols = { a: item, b: item }
        end
        def branched(item)
          { "k" => 1, "v" => (item ? item : 2) }.fetch("v")
        end
        def tapped(item)
          @tapped = { "a" => 1, "b" => item }.tap { }
        end
        def passed(item)
          pass({ "a" => 1, "b" => item })
        end
        def listed(item)
          [{ "a" => 1, "b" => item }].first
        end
        def counted(item)
          count({ "a" => 1, "b" => item })
        end
        def pass(h) = h
        def count(h) = h.size
        def memoed(item, flag)
          if flag
            @memoed ||= item
          else
            1
          end
        end
      end
    RUBY
    path = Pathname("Steepfile").realpath
    project = Steep::Project.new(steepfile_path: path)
    Steep::Project::DSL.parse(project, path.read, filename: path.to_s)
    service = Steep::Services::TypeCheckService.new(project: project)
    changes = %w[shop.rb shop.rbs].to_h do |name|
      [Pathname(name), [Steep::Services::ContentChange.string(File.read(name))]]
    end
    service.update(changes: changes)
    source = Pathname("shop.rb")
    service.typecheck_source(path: source, target: project.targets.first)
    file = service.source_files.fetch(source)
    typing = file.typing
    # The facts scarp adds, read from Steep's typing the way a reader that
    # writes exact types or none reads them.
    untyped = ->(node) { node.is_a?(Parser::AST::Node) && (typing.type_of(node: node).to_s == "untyped" rescue false) }
    lambda_block = lambda do |node|
      call = node.children[0]
      %i[block numblock itblock].include?(node.type) && call.is_a?(Parser::AST::Node) &&
        (call.type == :lambda || (call.type == :send && call.children[0].nil? && call.children[1] == :lambda))
    end
    argument = lambda do |node|
      case node.type
      when :hash, :kwargs then node.children.any? { _1.type == :pair && untyped.(_1.children[1]) }
      when :splat, :block_pass, :kwsplat then untyped.(node.children[0])
      else untyped.(node)
      end
    end
    # Whether an overload takes a call of this shape: the positional
    # arguments, a splat, the literal keywords, a keyword splat, a block.
    reachable = lambda do |type, args, block|
      fn = type.type
      next true unless fn.is_a?(RBS::Types::Function)
      next false if block ? type.block.nil? : type.block&.required
      pairs = args.select { _1.type == :kwargs }.flat_map(&:children)
      literal = ->(pair) { pair.type == :pair && %i[sym str].include?(pair.children[0].type) }
      keywords = pairs.select(&literal).map { _1.children[0].children[0].to_s }
      kwsplat = !pairs.all?(&literal)
      positional = args.reject { %i[kwargs block_pass].include?(_1.type) }
      splat = positional.any? { _1.type == :splat }
      takes = fn.rest_keywords || !(fn.required_keywords.empty? && fn.optional_keywords.empty?)
      named = !keywords.empty? || kwsplat
      count = positional.count { _1.type != :splat } + (named && !takes ? 1 : 0)
      required = fn.required_positionals.size + fn.trailing_positionals.size
      most = required + fn.optional_positionals.size
      fits = splat ? (fn.rest_positionals || most >= count) : (count >= required && (fn.rest_positionals || count <= most))
      next false unless fits
      next fn.required_keywords.empty? unless named
      next true if !takes || kwsplat
      known = (fn.required_keywords.keys + fn.optional_keywords.keys).map(&:to_s)
      (fn.rest_keywords || keywords.all? { known.include?(_1) }) && fn.required_keywords.keys.all? { keywords.include?(_1.to_s) }
    end
    returns = lambda do |type, index|
      next "<generic #{index}>" unless type.type_params.empty?
      builder = service.signature_services.fetch(:shop).current_subtyping.factory.definition_builder
      expand = lambda do |t, depth|
        next t if depth > 8
        if t.is_a?(RBS::Types::Alias)
          e = (builder.expand_alias2(t.name, t.args) rescue nil)
          next e ? expand.(e, depth + 1) : t
        end
        t.respond_to?(:map_type) ? t.map_type { expand.(_1, depth + 1) } : t
      end
      expand.(type.type.return_type, 0).to_s
    end
    chosen = lambda do |node, block = false|
      next false unless node.is_a?(Parser::AST::Node)
      next false if %i[def defs class module sclass].include?(node.type) || lambda_block.(node)
      if %i[block numblock itblock].include?(node.type)
        next chosen.(node.children[0], true) || node.children.drop(1).any? { chosen.(_1) }
      end
      args = node.children.drop(2).grep(Parser::AST::Node)
      if %i[send csend].include?(node.type) && args.any? { argument.(_1) }
        call = (typing.call_of(node: node) rescue nil)
        decls = call.respond_to?(:method_decls) ? call.method_decls.to_a : []
        with_block = block || args.any? { _1.type == :block_pass }
        next true if decls.any? do |decl|
          member = decl.method_def.member
          types = member.respond_to?(:overloads) ? member.overloads.map(&:method_type) : []
          types.each_with_index.select { |t, _| reachable.(t, args, with_block) }.map { |t, i| returns.(t, i) }.uniq.size > 1
        end
      end
      node.children.any? { chosen.(_1) }
    end
    # A hash literal's type joins its typed keys and values alone.
    unread = ->(node) { (typing.type_of(node: node).to_s == "untyped" rescue true) }
    # Where the joined part is untyped itself, nothing was left out.
    parts_of = lambda do |node|
      type = (typing.type_of(node: node) rescue nil)
      next [false, false] if type.is_a?(Steep::AST::Types::Any)
      next [true, true] unless type.is_a?(Steep::AST::Types::Name::Instance) && type.name.to_s == "::Hash" && type.args.size == 2
      type.args.map { !_1.is_a?(Steep::AST::Types::Any) }
    end
    branch = nil
    lossy = lambda do |node|
      key, value = parts_of.(node)
      node.children.any? do |element|
        case element.type
        when :pair then (key && (unread.(element.children[0]) || branch.(element.children[0]))) || (value && (unread.(element.children[1]) || branch.(element.children[1])))
        when :kwsplat then (key || value) && (unread.(element.children[0]) || branch.(element.children[0]))
        else false
        end
      end
    end
    lossy_read = nil
    lossy_call = lambda do |call, value|
      (call.children[0].is_a?(Parser::AST::Node) && lossy_read.(call.children[0])) ||
        call.children.drop(2).grep(Parser::AST::Node).flat_map { |a| [a, *(%i[hash kwargs].include?(a.type) ? a.children.select { _1.type == :pair }.map { _1.children[1] } : [])] }.any? do |a|
          lossy_read.(a) && ((typing.type_of(node: value).to_s.include?(typing.type_of(node: a).to_s)) rescue true)
        end
    end
    lossy_read = lambda do |node|
      case node.type
      when :hash then lossy.(node)
      when :send, :csend then lossy_call.(node, node)
      # The block node holds the call's value.
      when :block, :numblock, :itblock then %i[send csend].include?(node.children[0].type) && lossy_call.(node.children[0], node)
      when :array then node.children.any? { lossy_read.(_1.type == :splat ? _1.children[0] : _1) }
      when :begin, :kwbegin then lossy_read.(node.children.last)
      else false
      end
    end
    branch = lambda do |node|
      next false unless node.is_a?(Parser::AST::Node)
      parts = case node.type
              when :if, :case, :case_match then node.children.drop(1)
              when :when, :in_pattern, :begin, :kwbegin then [node.children.last]
              when :or, :and, :rescue then node.children
              when :resbody then [node.children[2]]
              when :ensure then [node.children[0]]
              when :ivasgn, :lvasgn, :gvasgn, :cvasgn then node.children[1..1]
              when :or_asgn, :and_asgn then node.children[1..1]
              end
      parts ? parts.any? { branch.(_1) } : untyped.(node) || lossy_read.(node)
    end
    loose = lambda do |*nodes|
      {chosen_by_untyped: nodes.any? { chosen.(_1) }, untyped_branch: nodes.any? { branch.(_1) }}.select { _2 }
    end
    results = []
    assignments = []
    locals = []
    visit = lambda do |node, method, parent|
      next unless node.is_a?(Parser::AST::Node)
      loc = node.loc.expression
      start = loc && {line: loc.line, column: loc.column}
      common = {start: start, class_name: "::Shop"}
      case node.type
      when :block
        next if node.children.first.type == :lambda
      when :def, :defs
        name, _, body = node.children.last(3)
        next if name == :missing
        value = body && %i[or_asgn and_asgn].include?(body.type) && %i[lvasgn ivasgn gvasgn].include?(body.children[0].type) ? body.children[0] : body
        method = common.merge(method_name: name.to_s, singleton: node.type == :defs,
                              body_type: value ? typing.type_of(node: value).to_s : "nil")
                       .merge(loose.(value)).merge(returns: [])
        results << method
      when :return
        value = node.children.first
        type = if node.children.size > 1
                 "[#{node.children.map { typing.type_of(node: _1).to_s }.join(", ")}]"
               else
                 value ? typing.type_of(node: value).to_s : "nil"
               end
        method[:returns] << {type: type}.merge(loose.(*node.children))
      when :ivasgn
        name, value = node.children
        type = typing.type_of(node: value || (parent.type == :op_asgn ? parent : node))
        assignments << common.merge(method_name: method&.fetch(:method_name), singleton: method.nil? || method[:singleton],
                                    name: name.to_s, type: type.to_s).merge(loose.(value))
      when :lvasgn
        # A write with a value, or `x op= v` as the value Steep gives the
        # op_asgn node; a target of a multiple assignment and `x ||= v` hold
        # no value node of their own.
        name, value = node.children
        if value || parent&.type == :op_asgn
          type = typing.type_of(node: value || parent)
          locals << common.merge(method_name: method&.fetch(:method_name), singleton: method.nil? || method[:singleton],
                                 name: name.to_s, type: type.to_s).merge(loose.(value))
        end
      end
      node.children.each { visit.call(_1, method, node) }
    end
    visit.call(file.node, nil, nil)
    json, status = Open3.capture2(binary, "check", "--format=json", "--results")
    abort "check failed" unless [0, 1].include?(status.exitstatus)
    actual = JSON.parse(json, symbolize_names: true).fetch(:files).find { _1[:path] == "shop.rb" }
    {results: results, assignments: assignments, locals: locals}.each do |key, expected|
      abort "#{key}: expected #{expected.inspect}, got #{actual[key].inspect}" unless actual.fetch(key) == expected
      puts "#{key}: #{expected.size} match"
    end
  end
end
