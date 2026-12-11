# The floor of a per-call bridge to a resident process: the round trip of an empty request
# to `scarp serve` over its pipes, with the one-line JSON answer parsed in Ruby.
#
#   cd <project> && bundle exec ruby ping.rb [COUNT]
require "json"
require_relative "scarp_typecheck"

count = (ARGV[0] || "20000").to_i
client = ScarpTypecheck::Client.new(File.join(Dir.pwd, "Steepfile"))
client.ping # waits until the server has loaded the project
t = Process.clock_gettime(Process::CLOCK_MONOTONIC)
c = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
count.times { JSON.parse(client.ping) }
wall = Process.clock_gettime(Process::CLOCK_MONOTONIC) - t
cpu = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) - c
puts format("%d round trips: %.1f us wall, %.1f us Ruby CPU each", count, 1e6 * wall / count, 1e6 * cpu / count)
