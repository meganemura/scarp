# Times `steep langserver` as an editor sees it: from the start to the first diagnostics of an
# opened file, then from each edit of that file to its new diagnostics. Run it with the
# environment the server should get (RUBYOPT with scarp_typecheck.rb for the hybrid).
#
#   cd <project> && bundle exec ruby lsp_bench.rb FILE [EDITS]
require "language_server-protocol"
require "json"
require "open3"

path = File.expand_path(ARGV.fetch(0))
edits = (ARGV[1] || "3").to_i
uri = "file://#{path}"
root = "file://#{Dir.pwd}"
clock = -> { Process.clock_gettime(Process::CLOCK_MONOTONIC) }

started = clock.()
stdin, stdout, wait = Open3.popen2("bundle", "exec", "steep", "langserver", "--jobs=#{ENV.fetch("JOBS", "4")}")
writer = LanguageServer::Protocol::Transport::Io::Writer.new(stdin)
reader = LanguageServer::Protocol::Transport::Io::Reader.new(stdout)
messages = Queue.new
Thread.new { reader.read { messages << _1 } }

def wait_for(messages)
  loop do
    m = messages.pop
    return m if yield(m)
  end
end

writer.write(id: 1, method: "initialize", params: { processId: Process.pid, rootUri: root, capabilities: {} })
wait_for(messages) { _1[:id] == 1 && _1.key?(:result) }
writer.write(method: "initialized", params: {})
text = File.read(path)
writer.write(method: "textDocument/didOpen", params: { textDocument: { uri: uri, languageId: "ruby", version: 1, text: text } })
first = wait_for(messages) { _1[:method] == "textDocument/publishDiagnostics" && _1[:params][:uri] == uri }
puts format("first diagnostics of %s: %.2f s after start (%d diagnostics)", File.basename(path), clock.() - started, first[:params][:diagnostics].size)

edits.times do |i|
  sleep 2
  text += "\n# edit #{i}\n"
  t = clock.()
  writer.write(method: "textDocument/didChange", params: { textDocument: { uri: uri, version: i + 2 }, contentChanges: [{ text: text }] })
  m = wait_for(messages) { _1[:method] == "textDocument/publishDiagnostics" && _1[:params][:uri] == uri }
  puts format("edit %d: diagnostics after %.2f s (%d diagnostics)", i + 1, clock.() - t, m[:params][:diagnostics].size)
end

writer.write(id: 2, method: "shutdown", params: nil)
wait_for(messages) { _1[:id] == 2 }
writer.write(method: "exit")
stdin.close
wait.join
