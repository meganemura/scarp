# frozen_string_literal: true

require_relative "test_helper"

class ServeChecksTest < Minitest::Test
  def test_complete_documents_after_edits
    binary = ScarpTestSupport.require_binary(self)
    Dir.mktmpdir("project with spaces") do |root|
      FileUtils.mkdir_p(["#{root}/lib", "#{root}/sig"])
      File.write("#{root}/Steepfile", "target :app do\n check 'lib'\n signature 'sig'\nend\n")
      File.write("#{root}/lib/a.rb", "class A; def v = 1; end\n")
      File.write("#{root}/lib/b.rb", "A.new.v.abs\n")
      Open3.popen2(Scarp.command_env, binary, "serve", "--checks") do |input, output, process|
        assert_equal "ready\n", output.gets
        # Revisit identical signatures with different Ruby inputs and
        # validation modes, including a failed parse between valid requests.
        %w[Integer Integer String String ( Integer Integer].each_with_index do |type, n|
          call = n.even? ? "abs" : "upcase"
          File.write("#{root}/lib/b.rb", "A.new.v.#{call}\n")
          File.write("#{root}/sig/a.rbs", "class A\n def v: () -> #{type}\nend\n")
          mode = n.even? ? "group" : "skip"
          document = "#{root}/response-#{n}.json"
          input.puts [mode, root, document].join("\t")
          input.flush
          reply = output.gets
          _, err, fresh = Open3.capture3(Scarp.command_env, binary, "check", "--format=json",
                                         "--calls", "--results", "--with-fixes", "--exact-joins",
                                         "--validate=#{mode}", "--output=fresh.json", chdir: root)
          assert_includes [0, 1], fresh.exitstatus, err
          assert_equal "#{fresh.exitstatus}\n", reply
          assert_equal File.binread("#{root}/fresh.json"), File.binread(document)
        end
        input.close
        assert process.value.success?
      end
    end
  end

  def test_optional_call_filter_preserves_full_output_on_a_match_or_missing_file
    binary = ScarpTestSupport.require_binary(self)
    Dir.mktmpdir("filter with spaces") do |root|
      FileUtils.mkdir_p(["#{root}/lib", "#{root}/sig"])
      File.write("#{root}/Steepfile", "target :app do\n check 'lib'\n signature 'sig'\nend\n")
      File.write("#{root}/sig/item.rbs", "class Item\n def price: () -> Integer\nend\n")
      File.write("#{root}/lib/a.rb", "Item.new.price\n")
      File.write("#{root}/lib/b.rb", "1.abs\n")
      _, err, fresh = Open3.capture3(Scarp.command_env, binary, "check", "--format=json",
                                     "--calls", "--results", "--with-fixes", "--exact-joins",
                                     "--validate=skip", "--output=fresh.json", chdir: root)
      assert_includes [0, 1], fresh.exitstatus, err
      Open3.popen2(Scarp.command_env, binary, "serve", "--checks") do |input, output, process|
        assert_equal "ready\n", output.gets
        query = "#{root}/requested"
        [["lib/a.rb", "::Item#price", true], ["lib/b.rb", "::Item#price", false],
         ["lib/a.rb", "::Item.price", false], ["lib/missing.rb", "::Item#price", true],
         ["lib/a.rb", "::Item#price", true]].each_with_index do |(path, name, full), n|
          File.write(query, "path\t#{path}\nname\t#{name}\n")
          document = "#{root}/output-#{n}"
          input.puts ["skip", root, document, query].join("\t")
          input.flush
          if full
            assert_equal "#{fresh.exitstatus}\n", output.gets
            assert_equal File.binread("#{root}/fresh.json"), File.binread(document)
          else
            assert_equal "3\n", output.gets
            refute File.exist?(document)
          end
        end
        input.close
        assert process.value.success?
      end
    end
  end
end
