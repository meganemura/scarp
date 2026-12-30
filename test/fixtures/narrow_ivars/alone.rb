# Runs one part of alone.txt, whose Ruby is the file given, and prints the lines that found nil.
$found = []
class NilClass
  # The run goes on behind a read that found nil, so one part can hold several.
  def name = $found << caller_locations(1, 1).first.lineno
end

require_relative "alone_base"
require File.join(File.dirname(ARGV.fetch(0)), "library.rb")
require ARGV.fetch(0)
C.new.run
puts $found.uniq.sort.join(" ")
