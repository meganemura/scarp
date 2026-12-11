# Calls on a block, a safe navigation, and text an encoder must escape.
class Post < Model
  validate_each(:title) do |record|
    record&.frobnicate(1, strict: true)
  end

  def touch_all(items, title)
    items.each { _1.missing_on_integer }
    title&.frobnicate(1, strict: true)
    tag(title: "café \"quoted\"\t", count: [1, 2].size)
    transaction { |t| t.commit }
  end
end
