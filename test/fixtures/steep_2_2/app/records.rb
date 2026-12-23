class Loops
  def shapes(shape, reply, tagged)
    case shape[:kind]
    when :circle
      shape[:radius].foo
    when :square
      shape[:side].foo
    else
      shape.foo
    end

    if shape[:kind] == :circle
      shape.foo
    else
      shape.foo
    end

    if reply[:ok]
      reply.foo
      reply[:value].foo
    else
      reply.foo
      reply[:error].foo
    end

    unless reply[:ok] && shape[:kind] == :square
      reply.foo
      shape.foo
    end

    case tagged[0]
    when :a then tagged.foo
    when :b then tagged[1].foo
    end

    kind = shape[:kind]
    shape.foo if kind == :circle
    return unless @desk.shape[:kind] == :circle

    @desk.shape.foo
    desk = @desk
    if desk.shape[:kind] == :circle
      desk.shape.foo
      desk.shape[:radius].foo
    end
    case desk.shape[:kind]
    when :circle, :square then desk.shape.foo
    when :triangle then desk.foo
    end
    case shape
    in { kind: :circle, radius: } then radius.foo
    in { kind: :square } then shape.foo
    end
  end

  def sizes(size)
    small = :small
    sizes(small)
    sizes(:huge)
    sizes(2)
    sizes(3)
    sizes([:small, :large].sample || 1)
    sizes(rand > 1 ? :small : :tiny)
    case size
    when :small, 1 then size.foo
    when :medium then size.foo
    else size.foo
    end
  end

  def names(one, two)
    one.foo
    two.foo
    two.first.foo
    Shelf.new.label.foo
    Shelf.new.label.text.foo
    Shelf.new.missing.foo
    a = one #: Never
    a.foo
    b = [] #: Array[NotThere]
    b.first.foo
    # @type var c: Nowhere
    c = 1
    c.foo
    3
  end
end
