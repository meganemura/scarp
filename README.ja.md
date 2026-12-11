# scarp

Rust で書いた Ruby の型検査器です。
[Steep](https://github.com/soutaro/steep) 2.1.0 とまったく同じ診断を出すことを目指しています。

`scarp check` は `steep check` と同じ `Steepfile` とシグネチャを読み、同じ診断を出します。
ファイル、範囲、重大度、コード、メッセージが同じです。
`--save-expectations` は Steep と同じ YAML を書きます。

## 状況

下の数字は、同じチェックアウトで `scarp check` と `steep check` を走らせて比べたものです。

| 題材 | Steep の診断 | scarp が一致 | scarp の余分 |
| --- | --- | --- | --- |
| Steep の smoke 44 件(v2.1.0) | 303 | 303 | 0 |
| Steep 本体のリポジトリ(v2.1.0)、既定の重大度 | 11 | 11 | 0 |
| Steep 本体のリポジトリ(v2.1.0)、`--severity-level=hint` | 3117 | 3117 | 0 |

検査器の下の層も、それぞれ手本と比べています。

| 層 | 比べる相手 | 結果 |
| --- | --- | --- |
| Ruby の木 | 同梱の全 gem と Prism の fixture での Steep のパーサー | 同じ木(非 UTF-8 のマジックコメントがある 2 件を除く) |
| RBS の木 | core と stdlib の全ファイルでの rbs gem | 同じ木 |
| RBS の定義 | core と全 stdlib ライブラリでの rbs gem の `DefinitionBuilder` | 72043 / 72043 |
| Steep の型とメソッド表 | Steep の `Factory` と `Interface::Builder` | 型 11692 / 11692、メソッド表 1558 / 1558 |

まだできないこと: Ruby ファイルの中の RBS インライン宣言と、UTF-8 と日本語のエンコーディング (Shift_JIS、Windows-31J、EUC-JP、eucJP-ms、CP51932) 以外のマルチバイトエンコーディングで書かれた非 ASCII のテキストを含む Ruby ソース。

## 使い方

```sh
scarp check                       # `steep check` と同じ
scarp check --save-expectations   # `steep check --save-expectations` と同じ
scarp check --jobs=2              # Steep を 2 ワーカーで動かしたときと同じ番号で型変数を付ける
scarp check --format=json         # 診断と、診断のあるメソッド呼び出しの型を JSON で出す
scarp check --format=json --calls # すべての Ruby ファイルのすべてのメソッド呼び出しと型も出す
scarp stats                       # `steep stats --format=csv` と同じ
```

`--format=json` は、Steep を自分のプロセスで動かしている道具のための出力です。
形式は [docs/json-output.md](docs/json-output.md) にあります。

core と stdlib のシグネチャは、入っている rbs 4.2.0 gem から読みます(`SCARP_RBS_DIR` で場所を変えられます)。

## 開発

```sh
bundle install                 # 手本の steep 2.1.0 と rbs 4.2.0
test/support/fetch-corpora     # 比べるテストが読む Steep と Prism のソース
cargo test --release
cargo build --release && bundle exec ruby test/compat/run.rb   # 上の smoke の数字
bundle exec ruby test/compat/run.rb --real --severity-level hint   # Steep 本体のリポジトリ
```

作りと、互換性の測り方は [docs/design.md](docs/design.md) にあります。
