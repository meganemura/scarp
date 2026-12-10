# scarp

Rust で書いた Ruby の型検査器です。
[Steep](https://github.com/soutaro/steep) 2.1.0 とまったく同じ診断を出すことを目指しています。

scarp はまだ初期の段階です。
RBS のシグネチャは読めますが、Ruby のコードの型検査はまだできません。

## 状況

| 段階 | 状態 |
| --- | --- |
| RBS のシグネチャを読む | core と stdlib の 250 ファイルすべてで rbs gem 4.2.0 と同じ木になる |
| Steepfile を読む | まだ |
| シグネチャの診断 | まだ |
| Ruby の診断 | まだ |

## 開発

```sh
bundle install   # 比べる相手の steep 2.1.0 と rbs 4.2.0
cargo test
cargo run -- rbs-dump path/to/file.rbs
```

作りと互換性の測り方は [docs/design.md](docs/design.md) にあります。
