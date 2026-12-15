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
        def missing
          1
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
    chosen = lambda do |node|
      next false unless node.is_a?(Parser::AST::Node)
      next false if %i[def defs class module sclass].include?(node.type) || lambda_block.(node)
      if %i[send csend].include?(node.type) && node.children.drop(2).any? { _1.is_a?(Parser::AST::Node) && argument.(_1) }
        call = (typing.call_of(node: node) rescue nil)
        decls = call.respond_to?(:method_decls) ? call.method_decls.to_a : []
        next true if decls.any? { (m = _1.method_def.member).respond_to?(:overloads) && m.overloads.size > 1 }
      end
      node.children.any? { chosen.(_1) }
    end
    branch = lambda do |node|
      next false unless node.is_a?(Parser::AST::Node)
      parts = case node.type
              when :if, :case, :case_match then node.children.drop(1)
              when :when, :in_pattern, :begin, :kwbegin then [node.children.last]
              when :or, :and, :rescue then node.children
              when :resbody then [node.children[2]]
              when :ensure then [node.children[0]]
              end
      parts ? parts.any? { branch.(_1) } : untyped.(node)
    end
    loose = lambda do |*nodes|
      {chosen_by_untyped: nodes.any? { chosen.(_1) }, untyped_branch: nodes.any? { branch.(_1) }}.select { _2 }
    end
    results = []
    assignments = []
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
      end
      node.children.each { visit.call(_1, method, node) }
    end
    visit.call(file.node, nil, nil)
    json, status = Open3.capture2(binary, "check", "--format=json", "--results")
    abort "check failed" unless [0, 1].include?(status.exitstatus)
    actual = JSON.parse(json, symbolize_names: true).fetch(:files).find { _1[:path] == "shop.rb" }
    {results: results, assignments: assignments}.each do |key, expected|
      abort "#{key}: expected #{expected.inspect}, got #{actual[key].inspect}" unless actual.fetch(key) == expected
      puts "#{key}: #{expected.size} match"
    end
  end
end
