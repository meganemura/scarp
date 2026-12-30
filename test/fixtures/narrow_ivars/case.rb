# What the cases of there.rb and nil.rb stand on.
class User
  def name = "a"
  def admin? = true
  def left?(_) = true
end

class Case
  def initialize
    @user = User.new
  end

  def clear
    @user = nil
  end
end

class Alone
  def initialize
    @user = User.new
  end
end

class Record < Case
  def self.before_save(name = nil, &block) = (@callback = name || block)
  def self.callback = @callback

  def save
    callback = self.class.callback
    callback.is_a?(Symbol) ? send(callback) : instance_exec(&callback)
  end
end

class Button
  def on(&block) = @block = block
  def press = @block.call
end

class Helper
  def visit(one) = one.clear
  def hold(one) = @one = one
  def work = @one.clear
end
