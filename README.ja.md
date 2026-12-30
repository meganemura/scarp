# Scarp

> [!WARNING]
> Scarp は実験段階にあり、実運用にはまだ適していません。
> プロジェクトで欠かせない型検査には、引き続き Steep を使ってください。
> どのリリースでも、動作、コマンドラインオプション、JSON 出力、Ruby API に変更や不具合が生じる可能性があります。
> また、開発がいつ終了するかもわかりません。

Scarp は Rust で実装した Ruby の型チェッカーです。

[Steep](https://github.com/soutaro/steep) 2.2.0 とまったく同じ診断を出すことを目指しています。

`scarp check` は `steep check` と同じ `Steepfile` とシグネチャを読み、同じ診断を出します。
ファイル、範囲、重大度、コード、メッセージが同じです。
`--save-expectations` は Steep と同じ YAML を書きます。

## 状況

下の数字は、同じチェックアウトで `scarp check` と `steep check` をどちらも 1 ジョブで走らせて比べたものです。
ジョブが複数だと Steep 2.2 は手の空いたワーカーにファイルを渡すので、`T(12)` のような型変数の番号は Steep 自身でも実行のたびに変わります。

| 題材 | Steep の診断 | Scarp が一致 | Scarp の余分 |
| --- | --- | --- | --- |
| Steep の smoke 45 件(v2.2.0) | 307 | 307 | 0 |
| Steep 本体のリポジトリ(v2.2.0)、既定の重大度 | 11 | 11 | 0 |
| Steep 本体のリポジトリ(v2.2.0)、`--severity-level=hint` | 3143 | 3143 | 0 |

検査器の下の層も、それぞれ手本と比べています。

| 層 | 比べる相手 | 結果 |
| --- | --- | --- |
| Ruby の木 | 同梱の全 gem と Prism の fixture での Steep のパーサー | 同じ木(非 UTF-8 のマジックコメントがある 2 件を除く) |
| RBS の木 | core と stdlib の全ファイルでの rbs gem | 同じ木 |
| RBS の定義 | core と全 stdlib ライブラリでの rbs gem の `DefinitionBuilder` | 78007 / 78007 |
| Steep の型とメソッド表 | Steep の `Factory` と `Interface::Builder` | 型 12431 / 12431、メソッド表 1584 / 1584 |

まだできないこと: Ruby ファイルの中の RBS インライン宣言と、UTF-8 と日本語のエンコーディング (Shift_JIS、Windows-31J、EUC-JP、eucJP-ms、CP51932) 以外のマルチバイトエンコーディングで書かれた非 ASCII のテキストを含む Ruby ソース。
正しいコードの検査中に Steep 自身が失敗して `Ruby::UnexpectedError` を hint で報告する箇所(`tag` が untyped のときの `tag.li(class: "a", **)` など)では、Scarp は何も報告しません。

## インストール

Scarp は、Apple シリコンの macOS と Linux(x86_64、aarch64。glibc 2.35 以降)向けにビルド済みのバイナリを入れた gem です。

```ruby
# Gemfile
gem "scarp", require: false, group: :development
```

`gem install scarp` でも入ります。
この gem は rbs 4.3.0 に依存します。
rbs 4.4.0 に固定しているプロジェクトでは、bundle の外に Scarp をインストールし、プロジェクトのディレクトリで `scarp check` を実行します。
ほかのプラットフォームでも gem は入りますが、`scarp` はバイナリのあるプラットフォームを示して止まります。
そのときは `cargo build --release` でビルドした Scarp を `SCARP_EXECUTABLE` で指定します。
gem の作りは [docs/gem.md](docs/gem.md) にあります。

## 使い方

```sh
scarp check                       # `steep check` と同じ
scarp check lib/shop.rb sig/shop.rbs # プロジェクトの型定義を読み、指定したファイルだけを検査する
scarp check --group=app.tests     # app ターゲットの tests グループを検査する
scarp check --no-type-check       # プロジェクトの型定義だけを検査する
scarp check --validate=skip       # 型定義を読み込み、Ruby ファイルだけを検査する
scarp check --save-expectations   # `steep check --save-expectations` と同じ
scarp check --with-expectations   # `steep check --with-expectations` と同じ
scarp check --format=github       # 診断を GitHub Actions の注釈として出す
scarp check -e '1.foo'            # 最初のターゲットのライブラリだけを読み、式を検査する
scarp check --jobs=2              # 2 ワーカーで動かしたつもりで型変数に番号を付ける
scarp check --format=json         # 診断と、診断のあるメソッド呼び出しの型を JSON で出す
scarp check --format=json --calls # すべての Ruby ファイルのすべてのメソッド呼び出しと型も出す
scarp stats                       # `steep stats --format=csv` と同じ
scarp coverage                    # 値を生む場所のうち、型が付いている数
```

`--group=app` はターゲットに直接属するファイルだけを、`'--group=app.*'` はグループに属するファイルも含めて検査します。
複数のグループを選ぶには `--group` を繰り返し指定します。
Steep と同様に、ファイルを明示すると `--group`、`--no-type-check`、`--validate` よりもファイルの指定が優先されます。
ファイルを明示せずに `--save-expectations` を使うと、ターゲットのパターンに一致するファイルのうち、上記のオプションで検査を省いたファイルの診断が保存先から削除されます。
ファイルを明示した場合は、Steep と同じく、指定しなかった型定義ファイルの診断が保存先から削除されます。

`--format=json` は、Steep を自分のプロセスで動かしている道具のための出力です。
形式は [docs/json-output.md](docs/json-output.md) にあります。
Steep と違う結果を出すフラグの一覧は [docs/extensions.md](docs/extensions.md) にあります。
どのフラグも、付けない限り働きません。

core と stdlib のシグネチャは、プロジェクトのロックファイルで指定した rbs gem (4.2.0、4.3.0、4.4.0 のいずれか) から読みます。
rbs の指定がなければ 4.3.0 を使います。
指定されたバージョンが未インストールか未対応の場合は検査を止めます。
いずれの場合も `SCARP_RBS_DIR` で読み込み先を指定できます。
ターゲットが読むライブラリ(core、stdlib、gem、rbs collection)は、解析と名前解決のあとに `~/.cache/scarp`(`$XDG_CACHE_HOME/scarp`、または `SCARP_CACHE_DIR`)へ置きます。
鍵はファイルの中身なので、同じファイルを読む次の実行はその作業を飛ばせます。
`SCARP_CACHE=0` でキャッシュを使わなくなります。
キャッシュがあってもなくても、Scarp の出力は変わりません。

Scarp は Ruby を動かさずに Steepfile を読みます。
Steepfile でよく使う Ruby だけを読み、それ以外があればメッセージを出して止まります。
読める範囲は [docs/steepfile.md](docs/steepfile.md) にあります。

## Ruby API

Ruby で書いた道具は、`Scarp.check` で検査を走らせ、`--format=json` の内容を Ruby の値(`Data`)で受け取れます。
型は `sig/scarp.rbs` にあります。

```ruby
require "scarp"

result = Scarp.check(dir: "path/to/project", calls: true)  # steepfile:、severity_level:、jobs: も渡せる
result.success?                                            # 診断が残れば false
result.diagnostics.each do |d|
  puts "#{d.code} #{d.start.line}:#{d.start.column} #{d.header}"
  puts "  on #{d.call.method_name} of #{d.call.receiver_type}" if d.call
end
result.files.select(&:calls).each do |file|      # 型付けのある Ruby ファイル
  untyped = file.calls.select(&:untyped?)
  puts "#{file.path}: #{untyped.size} untyped calls"
end
```

`jobs:` には整数か Ruby の `Integer()` で変換できる文字列を渡せます。
`jobs: "2"` と `jobs: 2` の検査結果は同じです。
省略するか `nil` を渡すと既定値を使います。
変換できない文字列を渡すと、バイナリを起動する前に `ArgumentError` が発生します。

検査が走れないとき(終了ステータス 2)、`Scarp.check` は Scarp の出したメッセージを持つ `Scarp::CheckFailed` を投げます。
バイナリを自分で動かす道具は、`Scarp.executable` でバイナリの場所を、`Scarp.command_env` で渡す環境変数を得られます。

## 開発

```sh
bundle install                 # 手本の steep 2.2.0 と rbs 4.3.0
test/support/fetch-corpora     # 比べるテストが読む Steep と Prism のソース
cargo test --release
script/test-ruby               # gem の Ruby API のテスト(素の `ruby` で動く)
bundle exec steep check        # Ruby API を sig/scarp.rbs と照らす
cargo build --release && bundle exec ruby test/compat/run.rb   # 上の smoke の数字
bundle exec ruby test/compat/run.rb --real --severity-level hint   # Steep 本体のリポジトリ
```

作りと、互換性の測り方は [docs/design.md](docs/design.md) にあります。
gem のリリースの手順は [docs/releasing.md](docs/releasing.md) にあります。
