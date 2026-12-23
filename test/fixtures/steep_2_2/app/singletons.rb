module Tools
  def build_all
    self.foo
    new("a").foo
    build("b").foo
    klass.foo
    [build("c"), 1]
  end
end

class Desk
  def self.build(name)
    new(name).foo
    new(name)
  end

  def self.klass = self

  class << self
    def extra
      self.foo
      build("a").foo
      klass.new("b").foo
    end
  end

  def initialize(name)
    @name = name
    def self.later
      self.foo
      name.foo
    end
  end

  def itself_again
    return 1 if rand > 1

    self
  end
end

desk = Desk.build("x")
desk.foo
Bench.build_all.foo
Chair.build_all.foo
Desk.klass.new("z").foo

def desk.hello
  self.foo
  name.foo
  shape[:kind].foo
  itself_again.foo
end

class << desk
  def bye
    self.foo
    name.foo
  end
end

class Loops
  def tag
    def @label.foo
      self.bar
      1.foo
    end

    def @desk.foo
      name.bar
    end

    x = Desk
    def x.foo
      build("a").bar
    end
  end
end

class Holder
  def @any.label
    self.bar
    name.bar
    1.foo
  end

  def @desk.label(x = 1)
    self.bar
    x.bar
    name.bar
    shape[:kind].bar
  end

  def @maybe.label = name.bar

  def @kind.label
    build("a").bar
    new("a").bar
  end

  def Desk.label
    build("a").bar
    [self, klass].bar
  end
end

lamp = Desk.new("a") #: Desk
def lamp.on = name.bar
