# @type var s: String
a = [2]
s = a.each.with_object([]) do |x, xs|
  xs << x
end
s = a.each.with_object([]) do |x, xs|
  xs << x
end
