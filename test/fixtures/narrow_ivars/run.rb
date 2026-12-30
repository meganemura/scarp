# Runs each class of there.rb and nil.rb, to hold the marks in them to what Ruby does.
require_relative "case"

failed = []
%w[there.rb nil.rb].each do |file|
  path = File.join(__dir__, file)
  before = Object.constants
  require path
  lines = File.readlines(path)
  (Object.constants - before).each do |name|
    run = Object.const_get(name)
    next unless run.is_a?(Class) && (run < Case || run < Alone)
    raised = begin
      run.new.run
      nil
    rescue NoMethodError => e
      e.backtrace_locations.first.lineno
    end
    failed << "#{name}: raised at #{raised.inspect}" if file == "there.rb" ? raised : !raised || !lines[raised - 1].include?("# nil")
  end
end
puts failed
exit failed.empty?
