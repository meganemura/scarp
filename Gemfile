# The reference implementation that scarp is measured against. Nothing in
# scarp loads it; test/support and the compatibility runs call it.
source "https://rubygems.org"

gem "steep", "2.1.0"
gem "rbs", "4.2.0"
# Steep parses Ruby with prism. Pin the prism scarp's ruby-prism crate is built from, so both
# sides parse with the same parser.
gem "prism", "2.1.0"
