# Reads of an instance variable that no run finds nil. Steep refuses each line marked `# there`, and
# `--narrow-ivars` none of them. `ruby run.rb` runs each class.

class Branch < Case
  def run
    if @user
      @user.name # there
    end
    unless @user.nil?
      @user.name # there
    end
    @user.name if @user # there
    @user ? @user.name : "" # there
    return if !@user
    @user.name # there
  end
end

class EarlyReturn < Case
  def run
    return unless @user
    @user.name # there
    [1].each { @user.name } # there
    [1].map do |n|
      @user.name * n # there
    end
  end
end

class Raises < Case
  def run
    raise "no user" if @user.nil?
    @user.name # there
  end
end

class Operators < Case
  def run
    @user && @user.name # there
    @user.nil? || @user.name # there
    @user && 1 > 0 && @user.name # there
    return if @user.nil? || @user.name.empty? # there
    @user.name # there
  end
end

class Memo < Case
  def run
    @other ||= User.new
    @other.name # there
    @other = nil
    @other ||= find || User.new
    @other.name # there
  end

  def find = [User.new, nil].last
end

class Written < Case
  def run
    @other = User.new
    @other.name # there
    @other, @third = User.new, User.new
    @other.name # there
    @third.name # there
    if (@fourth = [User.new].first)
      @fourth.name # there
    end
  end
end

class Safe < Case
  def run
    if @user&.name
      @user.name # there
    end
    return unless @user&.admin?
    @user.name # there
  end
end

class Cases < Case
  def run
    case @user
    when nil then 1
    else @user.name # there
    end
    case @user
    when User then @user.name # there
    end
    case
    when @user then @user.name # there
    end
  end
end

class Tested < Case
  def run
    if @user.is_a?(User)
      @user.name # there
    end
    if User === @user
      @user.name # there
    end
  end
end

# The call in between writes another variable, or one of another class.
class CallsBetween < Case
  def run
    return unless @user
    count
    @user.name # there
    @user.admin? # there
    Forgetful.new.forget
    @user.name # there
  end

  def count = @count = 1
end

class Forgetful
  def forget
    @user = nil
  end
end

class BothWrite < Case
  def run
    if @user
      @other = User.new
    else
      @other = User.new
    end
    @other.name # there
  end
end

class Loops < Case
  def run
    return unless @user
    n = 0
    while n < 2
      @user.name # there
      n += 1
    end
    until @other
      @other = User.new
    end
    @user.name # there
  end
end

class Rescues < Case
  def run
    return unless @user
    begin
      Integer("x")
    rescue ArgumentError
      @user.name # there
    ensure
      @user.name # there
    end
    @user.name # there
  end
end

class Memoized < Case
  def run
    return unless @user
    user
    @user.name # there
  end

  def user = @user ||= User.new
end

class LaterButNeverWritten < Case
  def initialize
    @fifth = User.new
  end

  def run
    return unless @fifth
    later { @fifth.name } # there
    @blocks.each(&:call)
  end

  def later(&block) = (@blocks = [block])
end
