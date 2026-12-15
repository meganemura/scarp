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
        method = common.merge(method_name: name.to_s, singleton: node.type == :defs,
                              body_type: body ? typing.type_of(node: body).to_s : "nil", return_types: [])
        results << method
      when :return
        value = node.children.first
        method[:return_types] << (value ? typing.type_of(node: value).to_s : "nil")
      when :ivasgn
        name, value = node.children
        type = typing.type_of(node: value || (parent.type == :op_asgn ? parent : node))
        assignments << common.merge(name: name.to_s, type: type.to_s, method_name: method&.fetch(:method_name),
                                    singleton: method.nil? || method[:singleton])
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
