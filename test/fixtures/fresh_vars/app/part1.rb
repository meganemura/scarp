# @type var s: String
a = [1]
s = a.each.with_object([]) do |x, xs|
  xs << x
end
