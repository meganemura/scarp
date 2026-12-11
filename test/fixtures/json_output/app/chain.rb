# A call chain on an untyped value, inside a singleton method and a block.
class Post
  def self.recent(scope)
    scope.where(published: true).order(:created_at).limit(3).map { |post| post.title.upcase }
  end
end
