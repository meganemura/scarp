# Calls without a send node of their own (a `when` clause, `super`, operator assignments), the
# roots of untyped call chains, typed calls, diagnostics on the arguments of a call, and a
# multibyte string in a class body that ends the file.
class Room < Model
  scope :open, -> { where(state: "open") }

  def self.find(id)
    new
  end

  def current_act
    @acts.last
  end

  def schedule(at, by)
    save(validate: at)
    update({ name: at }, touch: by.flag)
    @acts += [at]
    @count ||= 0
    @cache.fetch(:key).size
    by.speaker.name
    total = 0
    total += by.minutes
    @guest.score += 1
    @guest.label ||= "guest"
    @guest.rank &&= 2
    case by
    when String then 1
    when @guest then 2
    end
    Room.find(1).current_act
    Room.find(1).current_act.title.upcase
    log(Room.find(1), name.size + Room.find(1).current_act)
    nil
  end

  def undeclared(x)
    x.speaker.name
    helper.thing.other
  end

  # @type method annotated: (untyped) -> void
  def annotated(x)
    x.speaker.name
  end
end

class Stage < Room
  GREETING = "café ☕☕☕"
  scope :closed, -> { where(state: "closed") }

  def current_act
    super.first
  end

  def schedule(at, by)
    super(at, by).foo
    super(at, by) { |x| x }
  end
end
