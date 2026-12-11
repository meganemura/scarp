# Checks the gem's Ruby layer (lib/) against its signatures (sig/). The Rust sources are not
# Ruby; test/ holds Steep's own projects and fixtures, which scarp is measured on.
target :lib do
  signature "sig"
  check "lib"
  signature "sig-deps"
  library "json", "open3", "tempfile"
end
