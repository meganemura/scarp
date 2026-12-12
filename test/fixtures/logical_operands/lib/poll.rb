# A nested test keeps both paths through the outer condition.
class Poll
  def call(ready, ms)
    remaining = 0.0 + ms
    return "timeout" if nil || (!ready && remaining <= 0)
    "held"
  end

  def conjunction(ready)
    return "held" if true && (ready || false)
    "timeout"
  end

  def impossible
    return "timeout" if nil || false
    "held"
  end
end
