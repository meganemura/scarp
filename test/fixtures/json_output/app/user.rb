# A model as a Rails generator writes it, with calls an RBS generator has to resolve.
class User < Model
  has_many :posts, -> { order(:created_at) }, class_name: "Post", dependent: :destroy
  has_many :drafts, -> { where(published: false).recent }
  scope :named, -> { where(name: name_column) }

  def greet(other)
    save(validate: "yes")
    update({ name: other }, touch: 1)
    publish(at: Time.now, by: self)
    other.upcase(:ascii, mode: 1)
    opts = { touch: true }
    update({}, **opts)
    [1, 2].each { |i| reload(i) }
    other.each_char(&:missing)
    "hello, #{other}"
  end
end
