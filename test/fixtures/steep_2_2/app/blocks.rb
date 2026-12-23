class Loops
  def find(list)
    list.each { |n| break n if n > 1 }
    found = list.each { |n| break n if n > 1 }
    found.foo
    list.each { |n| break "x" if n > 1 }.foo
    list.each { |n| break if n > 1 }.foo
    list.each { |n| break n, 1 }.foo
    list.map { |n| next "s" if n > 1; n }.foo
    list.map { |n| next if n > 1; n }.foo
    list.map { |n| next n, 2 if n > 1; :a }.foo
    list.map { |n| next((n > 2 and break :b)) if n > 1; 1.0 }.foo
    list.map { |n| list.each { |m| next m }; next :outer }.foo
    list.map do |n|
      while true
        break "inner"
        next
      end
    end.foo
    list.map { next _1.to_s if _1 > 1; 1 }.foo
    list.each_with_object([]) { |n, memo| memo << n; next 3 }.foo
    list.inject { |a, b| next a if a > b; b.to_s }.foo
    list.reduce(0) { |a, b| next "x" if a > b; b }.foo
    nil
  end

  def run
    stop { |n| next 1 if n > 1; n.to_s }
    stop { |n| break "s" if n > 1; n.to_s }.foo
    stop { |n| break 3; n.to_s }.foo
    stop { |n| break }.foo
    each_name { |s| break s }.foo
    each_name { |s| next s }.foo
    fold(1) { |n| next "a" if n > 1; n + 1 }.foo
    fold(1) { |n| break "a" if n > 1; n + 1 }.foo
    pick { break 1 }.foo
    pick { next 1 }.foo
    pick { raise }.foo
    pick { next }.foo
    either { 1 }.foo
    either { break :x }.foo
    x = pick { next 1 if rand > 1; "s" } #: Integer | String
    x.foo
    y = [1].each { break _1 } #: String
    y.foo
    f = ->(a) { next a if a; 1 }
    f.foo
    g = ->(a) { return a if a; 1 } #: ^(Integer?) -> String
    g.call(1).foo
    pr = proc { |a| next 1; "s" }
    pr.foo
    loop { break 1 }.foo
    loop { break }.foo
    z = while true do break 3 end
    z.foo
    w = until rand > 1 do next end
    w.foo
    begin
      break
    end while true
    for i in [1, 2] do break i if i > 1 end.foo
    [1].each { |a, b = (rand > 1 ? (next 3) : 2)| b }.foo
    [[1]].each { |a| a.each { |b| break b }.foo }
    Array.new(3) { |i| next i.to_s if i > 1; i }.foo
    Hash.new { |h, k| next h[k] = 1 }.foo
    [1, 2].to_h { |n| next [n, "a"] if n > 1; [n.to_s, n] }.foo
    { a: 1 }.map { |k, v| next k if v > 1; v }.foo
    [3].sort_by { |n| next -n if n > 1; n.to_s }.foo
    [3].each_slice(2) { |s| break s }.foo
    [1].flat_map { |n| next [n] if n > 1; "s" }.foo
    [1].filter_map { |n| next if n > 1; n.to_s }.foo
    [1].find { |n| break 1.0 if n > 3; n > 1 }.foo
  end
end
