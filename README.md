# scarp

A Ruby type checker, written in Rust, that aims to report exactly what [Steep](https://github.com/soutaro/steep) 2.1.0 reports.

scarp is at an early stage. It reads RBS signatures; it does not type check Ruby code yet.

## Status

| Stage | State |
| --- | --- |
| Read RBS signatures | Same tree as the rbs gem 4.2.0 on all 250 core and stdlib files |
| Read the Steepfile | Not yet |
| Signature diagnostics | Not yet |
| Ruby diagnostics | Not yet |

## Development

```sh
bundle install   # steep 2.1.0 and rbs 4.2.0, the reference implementation
cargo test
cargo run -- rbs-dump path/to/file.rbs
```

See [docs/design.md](docs/design.md) for how scarp is built and how compatibility is measured.

[日本語](README.ja.md)
