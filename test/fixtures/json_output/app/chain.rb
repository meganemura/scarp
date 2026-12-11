# A call chain on an untyped value, inside a singleton method and a block.
class Post
  def self.recent(scope)
    scope.where(published: true).order(:created_at).limit(3).map { |post| post.title.upcase }
  end

  # Braced hashes as arguments: the types of their values, on an untyped receiver and in a
  # diagnostic on a call Steep cannot find.
  def self.drafts(scope, extra)
    scope.where({ state: "draft", count: 1, "raw" => 2, **extra }).limit(2)
    lookup({ id: 1 }, { name: :first })
  end
end
