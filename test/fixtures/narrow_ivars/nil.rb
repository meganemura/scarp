# Reads that a run finds nil. Each line marked `# nil` is refused with `--narrow-ivars` as without
# it. `ruby run.rb` runs each class and wants the NoMethodError on that line.

class NotTested < Case
  def run
    unless @other
      @other.name # nil
    end
  end
end

class CallClears < Case
  def run
    return unless @user
    clear
    @user.name # nil
  end
end

class CallClearsThroughAnother < Case
  def run
    return unless @user
    step
    @user.name # nil
  end

  def step = [1].each { finish }

  def finish = clear
end

class Super < Case
  def clear
    return unless @user
    super
    @user.name # nil
  end

  def run = clear
end

class BlockClears < Case
  def run
    return unless @user
    [1].each { @user = nil }
    @user.name # nil
  end
end

class BlockRunsAgain < Case
  def run
    return unless @user
    [1, 2].each do
      @user.name # nil
      clear
    end
  end
end

class LoopRunsAgain < Case
  def run
    return unless @user
    n = 0
    while n < 2
      @user.name # nil
      @user = nil
      n += 1
    end
  end
end

class BreakLeaves < Case
  def run
    until @other
      break
    end
    @other.name # nil
  end
end

class NextStarts < Case
  def run
    n = 0
    while n < 2
      n += 1
      next if n > 0
      @other = User.new
    end
    @other.name # nil
  end
end

class LaterBlock < Case
  def run
    return unless @user
    later = -> {
      @user.name # nil
    }
    @user = nil
    later.call
  end
end

class LaterBlockOfAMethod < Case
  def run
    return unless @user
    keep do
      @user.name # nil
    end
    clear
    @kept.call
  end

  def keep(&block) = @kept = block
end

class KeptBlockClears < Case
  def run
    wipe = -> { @user = nil }
    return unless @user
    wipe.call
    @user.name # nil
  end
end

class KeptBlockOfAnother < Case
  def run
    button = Button.new
    button.on { @user = nil }
    return unless @user
    button.press
    @user.name # nil
  end
end

class YieldsToTheCaller < Case
  def run = look { clear }

  def look
    return unless @user
    yield
    @user.name # nil
  end
end

class CallsTheCallersBlock < Case
  def run = look { clear }

  def look(&block)
    return unless @user
    block.call
    @user.name # nil
  end
end

class HandsTheCallersBlockOn < Case
  def run = look { clear }

  def look(&block)
    return unless @user
    [1].each(&block)
    @user.name # nil
  end
end

class BlockByName < Case
  def run
    return unless @user
    [1].each(&method(:clear_with))
    @user.name # nil
  end

  def clear_with(_) = clear
end

# No class of there.rb is above or below this one: what a thread writes is never narrowed.
class Shared < Alone
  def run
    Thread.new { sleep 0.05; @user = nil }
    return unless @user
    sleep 0.1
    @user.name # nil
  end
end

class InAThread < Case
  def run
    return unless @user
    thread = Thread.new do
      sleep 0.05
      @user.name # nil
    end
    thread.report_on_exception = false
    @user = nil
    thread.join
  end
end

class Sends < Case
  def run
    return unless @user
    send(:clear)
    @user.name # nil
  end
end

class SendsAnyName < Case
  def run
    return unless @user
    name = %w[cle ar].join
    send(name)
    @user.name # nil
  end
end

class SetsByName < Case
  def run
    return unless @user
    instance_variable_set(:@user, nil)
    @user.name # nil
  end
end

class SetsByAnyName < Case
  def run
    return unless @user
    instance_variables.each { |name| instance_variable_set(name, nil) }
    @user.name # nil
  end
end

class Removes < Case
  def run
    return unless @user
    remove_instance_variable(:@user)
    @user.name # nil
  end
end

class Evals < Case
  def run
    return unless @user
    instance_eval("@user = nil")
    @user.name # nil
  end
end

class Setter < Case
  attr_writer :user

  def run
    return unless @user
    self.user = nil
    @user.name # nil
  end
end

class Aliased < Case
  alias wipe clear

  def run
    return unless @user
    wipe
    @user.name # nil
  end
end

class Defined < Case
  define_method(:wipe) { @user = nil }

  def run
    return unless @user
    wipe
    @user.name # nil
  end
end

class HandedOn < Case
  def run
    return unless @user
    Helper.new.visit(self)
    @user.name # nil
  end
end

class HandedOnBefore < Case
  def run
    helper = Helper.new
    helper.hold(self)
    return unless @user
    helper.work
    @user.name # nil
  end
end

class OwnName < Case
  def run
    me = self
    return unless @user
    me.clear
    @user.name # nil
  end
end

class TapsItself < Case
  def run
    return unless @user
    tap(&:clear)
    @user.name # nil
  end
end

class ClearsInTheTest < Case
  def run
    if @user && clear.nil?
      @user.name # nil
    end
  end
end

class ClearsInTheArguments < Case
  def run
    return unless @user
    p(clear)
    @user.name # nil
  end

  def p(_) = 1
end

class ClearsBehindTheSafeCall < Case
  def run
    if @user&.left?(clear)
      @user.name # nil
    end
  end
end

class RescueAfterTheWrite < Case
  def run
    return unless @user
    begin
      @user = nil
      Integer("x")
    rescue ArgumentError
      @user.name # nil
    end
  end
end

class EnsureAfterTheWrite < Case
  def run
    return unless @user
    begin
      clear
    ensure
      @user.name # nil
    end
  end
end

class AfterTheRescue < Case
  def run
    begin
      Integer("x")
      @other = User.new
    rescue ArgumentError
    end
    @other.name # nil
  end
end

class AfterTheEnsure < Case
  def run
    return unless @user
    begin
      1
    ensure
      clear
    end
    @user.name # nil
  end
end

class Retried < Case
  def run
    return unless @user
    begin
      @user.name # nil
      Integer("x")
    rescue ArgumentError
      @user = nil
      retry
    end
  end
end

class OneBranch < Case
  def run
    if @count
      @other = User.new
    end
    @other.name # nil
  end
end

class WhenBranch < Case
  def run
    return unless @user
    case @count
    when nil then clear
    else 1
    end
    @user.name # nil
  end
end

class WritesNil < Case
  def run
    return unless @user
    @user = [User.new].first(0).first
    @user.name # nil
  end
end

class WritesTwo < Case
  def run
    return unless @user
    @user, @other = nil, User.new
    @user.name # nil
  end
end

class AndWrites < Case
  def run
    return unless @user
    @user &&= [User.new].first(0).first
    @user.name # nil
  end
end

class ForWrites < Case
  def run
    return unless @user
    for @user in [User.new, nil] do end
    @user.name # nil
  end
end

class Callback < Record
  before_save :clear

  def run
    return unless @user
    save
    @user.name # nil
  end
end

class CallbackBlock < Record
  before_save { @user = nil }

  def run
    return unless @user
    save
    @user.name # nil
  end
end

class Below < Case
  def run
    return unless @user
    step
    @user.name # nil
  end

  def step = nil
  def self.new = self == Below ? Lower.new : super
end

class Lower < Below
  def step = clear
end

module Clearing
  def step = clear
end

class Mixed < Case
  include Clearing

  def run
    return unless @user
    step
    @user.name # nil
  end
end

class OtherSelf < Case
  def run
    return unless @user
    other = OtherSelf.new
    other.clear
    other.instance_exec do
      # @type self: OtherSelf
      @user.name # nil
    end
  end
end

class Redefines < Case
  def run
    return unless @user
    def self.look
      @user.name # nil
    end
    clear
    look
  end
end

class SetterInAMultipleWrite < Case
  attr_writer :user

  def run
    @user, self.user = User.new, nil
    @user.name # nil
  end
end

class SplatTakesNothing < Case
  def run
    @user, @other = *[]
    @user.name # nil
  end
end

class SuperCallsBack < Record
  before_save :forget

  def forget = clear

  def save = super

  def run
    return unless @user
    save
    @user.name # nil
  end
end

class SameNameInALibrary < Case
  def run
    return unless @user
    [1].each(&method(:wipe))
    @user.name # nil
  end

  def wipe(_) = clear
end

class SafeCallOnItself < Case
  def run
    return unless @user
    self&.clear
    @user.name # nil
  end
end

class ToProc < Case
  def run
    return unless @user
    [self].each(&:clear)
    @user.name # nil
  end
end

class Interpolates < Case
  def to_s = clear.to_s

  def run
    return unless @user
    "#{self}"
    @user.name # nil
  end
end

class OperatorOnItself < Case
  def +(_) = clear

  def run
    return unless @user
    self + 1
    @user.name # nil
  end
end

class DefaultArgument < Case
  def run
    return unless @user
    helper
    @user.name # nil
  end

  def helper(value = clear) = value
end

class CaseEquality < Case
  def ===(_) = !clear.nil?

  def run
    return unless @user
    case 1
    when self then nil
    end
    @user.name # nil
  end
end

class Compares < Case
  def ==(other) = clear.nil? && other

  def run
    return unless @user
    1 if self != 2
    @user.name # nil
  end
end

class ElementWrite < Case
  def []=(_, _)
    clear
  end

  def run
    return unless @user
    self[1] = 2
    @user.name # nil
  end
end

class ElementOrWrite < Case
  def [](_) = nil
  def []=(_, _)
    clear
  end

  def run
    return unless @user
    self[1] ||= 2
    @user.name # nil
  end
end

class WrittenInAString < Case
  def run
    return unless @user
    "#{@user = nil}"
    @user.name # nil
  end
end

class WrittenInAPattern < Case
  def run
    return unless @user
    case [1, 2]
    in [Integer, Integer] if (@user = nil).nil?
      1
    end
    @user.name # nil
  end
end

class BeginEndUntil < Case
  def run
    return unless @user
    begin
      @user = nil
    end until true
    @user.name # nil
  end
end

class NumberedBlock < Case
  def run
    return unless @user
    [1].each { @user = nil if _1 }
    @user.name # nil
  end
end

class RescueModifier < Case
  def run
    return unless @user
    (clear; raise) rescue nil
    @user.name # nil
  end
end
