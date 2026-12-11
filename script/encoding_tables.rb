# Writes src/ruby/encoding_tables.rs and src/ruby/encoding_tables.bin: what this Ruby's
# `String#encode("UTF-8")` does to a source whose magic comment names another encoding, for the
# encodings scarp transcodes. Run it with the Ruby Steep runs on:
#
#   ruby script/encoding_tables.rb
#
# The parser gem re-encodes such a source to UTF-8 before Steep parses it, so a file reads as
# Ruby's converters read it. The tables hold, for each byte or byte sequence, the one code point
# it converts to, or 0xFFFF where the sequence is invalid or has no conversion: either raises
# an `EncodingError`, and Steep keeps no data for the file then.
#
# - Single-byte encodings (every byte a character): 256 entries.
# - The Shift_JIS family: 256 single bytes, then lead 0x81..=0xFC by trail 0x40..=0xFC.
# - The EUC-JP family: 256 single bytes, then lead 0x8E..=0xFE by trail 0xA1..=0xFE, then
#   0x8F followed by 0xA1..=0xFE twice.
#
# The script checks that every character Ruby converts lies in those ranges, that a single
# byte never leads a longer character, and that the decoding scarp does over the tables gives
# what Ruby gives on random text.

ROOT = File.expand_path("..", __dir__)
UNDEFINED = 0xFFFF

def code_point(bytes, enc)
  s = bytes.dup.force_encoding(enc)
  return nil unless s.valid_encoding? && s.length == 1
  cps = s.encode("UTF-8").codepoints
  cps.size == 1 && cps[0] < UNDEFINED ? cps[0] : :unconvertible
rescue Encoding::UndefinedConversionError, Encoding::InvalidByteSequenceError
  nil
end

def table(enc, keys)
  keys.map do |bytes|
    cp = code_point(bytes, enc)
    raise "#{enc} #{bytes.unpack1("H*")} converts to more than one code point" if cp == :unconvertible
    cp || UNDEFINED
  end
end

def singles(enc) = table(enc, (0..255).map { [_1].pack("C") })

SJIS_TWO = (0x81..0xFC).flat_map { |a| (0x40..0xFC).map { |b| [a, b].pack("C*") } }
EUC_TWO = (0x8E..0xFE).flat_map { |a| (0xA1..0xFE).map { |b| [a, b].pack("C*") } }
EUC_THREE = (0xA1..0xFE).flat_map { |a| (0xA1..0xFE).map { |b| [0x8F, a, b].pack("C*") } }

# The multibyte encodings scarp transcodes, with the family that lays out their tables.
MULTIBYTE = {
  "Shift_JIS" => :sjis, "Windows-31J" => :sjis,
  "EUC-JP" => :euc, "eucJP-ms" => :euc, "CP51932" => :euc
}.freeze

def single_byte?(enc)
  (0..255).all? { [_1].pack("C").force_encoding(enc).valid_encoding? }
end

def converter?(enc)
  "\x80".b.force_encoding(enc).encode("UTF-8")
  true
rescue Encoding::ConverterNotFoundError
  false
rescue EncodingError
  true
end

# Every two-byte character of `enc` must be one the family's table covers.
def check_ranges(enc, family)
  (0x80..0xFF).each do |a|
    (0x00..0xFF).each do |b|
      bytes = [a, b].pack("C*")
      next unless code_point(bytes, enc)
      covered = family == :sjis ? (0x81..0xFC).cover?(a) && (0x40..0xFC).cover?(b) : (0x8E..0xFE).cover?(a) && (0xA1..0xFE).cover?(b)
      raise "#{enc}: #{bytes.unpack1("H*")} is outside the table" unless covered
    end
  end
end

# The decoding `src/ruby/encoding.rs` does, written the same way.
def decode(bytes, kind, tables)
  out = []
  b = bytes.bytes
  i = 0
  single = tables[:single]
  while i < b.size
    c = b[i]
    if single[c] != UNDEFINED
      out << single[c]
      i += 1
      next
    end
    case kind
    when :single then return nil
    when :sjis
      t = b[i + 1] or return nil
      return nil unless (0x81..0xFC).cover?(c) && (0x40..0xFC).cover?(t)
      cp = tables[:two][(c - 0x81) * 189 + (t - 0x40)]
      return nil if cp == UNDEFINED
      out << cp
      i += 2
    when :euc
      if c == 0x8F
        t, u = b[i + 1], b[i + 2]
        return nil unless t && u && (0xA1..0xFE).cover?(t) && (0xA1..0xFE).cover?(u)
        cp = tables[:three][(t - 0xA1) * 94 + (u - 0xA1)]
        return nil if cp == UNDEFINED
        out << cp
        i += 3
      else
        t = b[i + 1] or return nil
        return nil unless (0x8E..0xFE).cover?(c) && (0xA1..0xFE).cover?(t)
        cp = tables[:two][(c - 0x8E) * 94 + (t - 0xA1)]
        return nil if cp == UNDEFINED
        out << cp
        i += 2
      end
    end
  end
  out.pack("U*")
end

def ruby_decode(bytes, enc)
  s = bytes.dup.force_encoding(enc)
  return nil unless s.valid_encoding?
  s.encode("UTF-8")
rescue EncodingError
  nil
end

# Random text of characters from `pool` and some random bytes.
def check_decoding(enc, kind, tables, pool)
  rng = Random.new(1)
  2000.times do
    bytes = Array.new(rng.rand(1..6)) { rng.rand < 0.9 ? pool.sample(random: rng) : [rng.rand(256)].pack("C") }.join.b
    ours = decode(bytes, kind, tables)
    theirs = ruby_decode(bytes, enc)
    next if ours == theirs || (ours && theirs && ours.b == theirs.b)
    raise "#{enc}: #{bytes.unpack1("H*")} decodes to #{ours.inspect}, Ruby gives #{theirs.inspect}"
  end
end

blob = +"".b
put = ->(values) do
  offset = blob.bytesize / 2
  blob << values.pack("v*")
  offset
end

rows = [] # [canonical name, kind, ascii_compatible, single offset, two offset, three offset]
Encoding.list.each do |enc|
  name = enc.name
  kind =
    if enc.dummy? then :dummy
    elsif enc == Encoding::ASCII_8BIT then :binary
    elsif enc == Encoding::UTF_8 then :utf8
    elsif enc == Encoding::US_ASCII then :ascii
    elsif !converter?(enc) then :no_converter
    elsif MULTIBYTE.key?(name) then MULTIBYTE.fetch(name)
    elsif single_byte?(enc) then :single
    else :unsupported
    end
  offsets = [nil, nil, nil]
  case kind
  when :single
    single = singles(enc)
    check_decoding(name, :single, { single: single }, (0..255).map { [_1].pack("C") })
    offsets[0] = put.(single)
  when :sjis, :euc
    check_ranges(enc, kind)
    tables = { single: singles(enc) }
    tables[:two] = table(enc, kind == :sjis ? SJIS_TWO : EUC_TWO)
    tables[:three] = table(enc, EUC_THREE) if kind == :euc
    led = (0..255).select { tables[:single][_1] != UNDEFINED }
    keys = kind == :sjis ? SJIS_TWO : EUC_TWO + EUC_THREE
    values = kind == :sjis ? tables[:two] : tables[:two] + tables[:three]
    keys.zip(values).each do |k, v|
      raise "#{name}: single byte #{k.bytes[0]} leads #{k.unpack1("H*")}" if v != UNDEFINED && led.include?(k.bytes[0])
    end
    pool = (0..127).map { [_1].pack("C") } + keys.zip(values).select { _2 != UNDEFINED }.map(&:first)
    check_decoding(name, kind, tables, pool)
    offsets[0] = put.(tables[:single])
    offsets[1] = put.(tables[:two])
    offsets[2] = put.(tables[:three]) if kind == :euc
  end
  rows << [name, kind, enc.ascii_compatible?, *offsets]
end

aliases = Encoding.name_list.filter_map do |n|
  enc = Encoding.find(n) rescue nil
  enc && [n.downcase, enc.name]
end.uniq.sort

File.binwrite(File.join(ROOT, "src/ruby/encoding_tables.bin"), blob)
kind_name = { dummy: "Dummy", binary: "Binary", utf8: "Utf8", ascii: "UsAscii", no_converter: "NoConverter",
              sjis: "ShiftJis", euc: "EucJp", single: "SingleByte", unsupported: "Unsupported" }
opt = ->(v) { v ? "Some(#{v})" : "None" }
File.open(File.join(ROOT, "src/ruby/encoding_tables.rs"), "w") do |f|
  f.puts "//! The encodings Ruby #{RUBY_VERSION} knows, by every name `Encoding.find` takes, and where"
  f.puts "//! `encoding_tables.bin` holds the conversion of each to UTF-8. Generated by"
  f.puts "//! `script/encoding_tables.rb`; do not edit."
  f.puts
  f.puts "use super::encoding::{Encoding, Kind};"
  f.puts
  f.puts "/// Each encoding: its name, how scarp reads it, whether it is ASCII-compatible, and the"
  f.puts "/// offsets (in 16-bit entries) of its single-byte, two-byte and three-byte tables."
  f.puts "#[rustfmt::skip]"
  f.puts "pub const ENCODINGS: [Encoding; #{rows.size}] = ["
  rows.each do |name, kind, ascii, s, t, u|
    f.puts "    Encoding { name: #{name.inspect}, kind: Kind::#{kind_name.fetch(kind)}, ascii_compatible: #{ascii}, single: #{opt.(s)}, two: #{opt.(t)}, three: #{opt.(u)} },"
  end
  f.puts "];"
  f.puts
  f.puts "/// Every name of an encoding, lowercased, with the name of the encoding it finds; sorted."
  f.puts "#[rustfmt::skip]"
  f.puts "pub const ALIASES: [(&str, &str); #{aliases.size}] = ["
  aliases.each { |a, n| f.puts "    (#{a.inspect}, #{n.inspect})," }
  f.puts "];"
end
warn "wrote #{rows.size} encodings, #{aliases.size} names, #{blob.bytesize} bytes of tables"
