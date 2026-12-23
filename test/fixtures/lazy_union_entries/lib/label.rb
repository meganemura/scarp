# A call on `String | Symbol` reads one method of the union's shape. Steep joins the overloads
# of that method alone, so the fresh variable the block below prints is numbered as if the
# union had no other common method.
class Label
  # @type method brief: (untyped) -> String
  def brief(value)
    case value
    when String, Symbol then value.inspect
    else value.to_s
    end
  end

  # @type method pick: (Array[Integer]) -> void
  def pick(numbers)
    numbers.each_with_object("") do |_number, memo| # @type var memo: Hash[Symbol, String]
      memo
    end
  end
end
