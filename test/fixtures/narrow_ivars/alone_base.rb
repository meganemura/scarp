# What each part of alone.txt starts from.
class User
  attr_accessor :email, :boss
  def name = "a"
  def initialize(email = nil) = @email = email
end

class Case
  def initialize = @user = User.new
  def clear = @user = nil
end
