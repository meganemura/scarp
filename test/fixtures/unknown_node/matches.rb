class Matches
  def first(text)
    text =~ /a+/ && $&
  end

  def fallback(text)
    $` || text
  end

  def nested(text)
    text.gsub(/b/) { $'.to_s }
    [text =~ /c/ && $+, 1]
  end
end
