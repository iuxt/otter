<h1 align="center">Quiet.md</h1>

<p align="center">
  <b>速くて静かな、ローカルのノートアプリです。</b><br>
  Rust + GPUI でネイティブに描画します。ノートはあなたのコンピューターに、Feishu（Lark）の DocxXML 形式で保存されます。
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · 日本語 · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <a href="https://github.com/iuxt/quiet-md/releases"><img src="https://img.shields.io/github/v/release/iuxt/quiet-md?label=release&color=2f6feb" alt="最新リリース"></a>
  <a href="https://github.com/iuxt/quiet-md/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/iuxt/quiet-md/ci.yml?branch=main&label=CI" alt="CI のステータス"></a>
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey" alt="macOS、Windows、Linux">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-dea584?logo=rust" alt="Rust と GPUI で構築">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/iuxt/quiet-md?color=green" alt="MIT ライセンス"></a>
  <img src="https://img.shields.io/badge/status-stable-green" alt="正式版">
</p>

<p align="center">
  <a href="https://github.com/iuxt/quiet-md/releases"><img src="docs/images/download-macos.svg" height="56" alt="macOS 版をダウンロード"></a>
  &nbsp;
  <a href="https://github.com/iuxt/quiet-md/releases"><img src="docs/images/download-windows.svg" height="56" alt="Windows 版をダウンロード"></a>
  &nbsp;
  <a href="https://github.com/iuxt/quiet-md/releases"><img src="docs/images/download-linux.svg" height="56" alt="Linux 版をダウンロード"></a>
</p>

<p align="center">
  <a href="https://quiet.md/?lang=en"><b>Web サイト</b></a> ·
  <a href="#ダウンロード"><b>ダウンロード</b></a> ·
  <a href="#パフォーマンス">パフォーマンス</a> ·
  <a href="#機能">機能</a> ·
  <a href="CONTRIBUTING.md">コントリビュート</a>
</p>

<p align="center">
  <img src="docs/images/home.png" width="100%" alt="Quiet.md のホーム画面。左にドキュメントツリー、右にドキュメントの一覧があります。">
</p>

> [!NOTE]
> バグを見つけたり、アイデアがあったりしたら、[issue を作成](https://github.com/iuxt/quiet-md/issues)してください。プルリクエストを送ってもらえると、もっとうれしいです。

## Quiet.md を選ぶ理由

**⚡ 速い。ネイティブならではの速さです。** インターフェースはすべて、Rust と [GPUI](https://www.gpui.rs/) によって GPU で描画されます。WebView も Electron も使っていません。100 万文字のドキュメントでも、入力、削除、スクロールはすべて P95 で 1 フレームあたり 6 ms 未満に収まります。

**🔒 ローカルファースト。ファイルはあなたのものです。** アカウントもクラウドもなく、デフォルトでは何もネットワークに送られません。ライブラリはコンピューター上の普通のフォルダーです。`quiet.json` がドキュメントの階層と表示タイトルを管理し、本文は固定の `Notes/<UUID>.xml`に保存されます。移動や名前変更ではメタデータだけが変わります。Git、iCloud、お好きな同期ツールで管理できます。Quiet.md を使うのをやめても、ファイルはそのまま残ります。

**📝 Feishu（Lark）の DocxXML に対応した、本格的なリッチテキストエディター。** ノートは Feishu（Lark）ドキュメントで使われている DocxXML 形式で保存されるので、コピー＆ペースト、インポート、エクスポートでも構造が保たれます。見出し、ToDo、表、段組み、コールアウト、コード、数式、画像、添付ファイルなど、ドキュメントを書くときに使うブロックがすべて揃っています。

## ダウンロード

<p align="center">
  <a href="https://github.com/iuxt/quiet-md/releases"><img src="docs/images/download-macos.svg" height="56" alt="macOS 版をダウンロード"></a>
  &nbsp;
  <a href="https://github.com/iuxt/quiet-md/releases"><img src="docs/images/download-windows.svg" height="56" alt="Windows 版をダウンロード"></a>
  &nbsp;
  <a href="https://github.com/iuxt/quiet-md/releases"><img src="docs/images/download-linux.svg" height="56" alt="Linux 版をダウンロード"></a>
</p>

| プラットフォーム | パッケージ | 要件 |
|---|---|---|
| **macOS**（Apple シリコン） | [quiet-md-macos-arm64.zip](https://github.com/iuxt/quiet-md/releases) | macOS 13 以降 |
| **Windows**（x64） | [quiet-md-windows-x64-setup.exe](https://github.com/iuxt/quiet-md/releases) | Windows 10 バージョン 1809 以降 |
| **Linux**（x86_64、試験的） | [quiet-md-x86_64.AppImage](https://github.com/iuxt/quiet-md/releases) | glibc 2.35 以降（Ubuntu 22.04 以降） |
| **macOS**（Intel） | [quiet-md-macos-x86_64.zip](https://github.com/iuxt/quiet-md/releases) | macOS 13 以降 |

- **macOS**: 展開して、`quiet.md.app` をアプリケーションフォルダーにドラッグします。アプリは ad-hoc 署名で、Apple の公証を受けていません。
- **Windows**: インストーラーを実行します。デフォルトでは現在のユーザーだけにインストールされ、アンインストールしてもノートが削除されることはありません。初回の起動時に SmartScreen が表示された場合は、**詳細情報 → 実行** をクリックしてください。
- **Linux**（試験的）: `chmod +x quiet-md-*.AppImage` を実行してから起動します。FUSE がない場合は `--appimage-extract-and-run` を付けてください。新しいバージョンは手動でダウンロードしてインストールしてください。現在の対話的なテストは Wayland 上の Omarchy のみです。詳しくは [Linux の説明](CONTRIBUTING.md#linux-experimental)を参照してください。

現在は [iuxt/quiet-md Releases](https://github.com/iuxt/quiet-md/releases) で**正式版**を配布しています。macOS は ad-hoc 署名で未公証、Windows インストーラーは未署名です。手動でダウンロードしてインストールしてください。各パッケージに SHA-256 を添付しています。[公開の説明](docs/RELEASES.md)を参照してください。

初回起動時に、表示言語、ライブラリの場所、クイックノートのショートカットを選べます。フォルダーを選んで、その中の Markdown ノートを DocxXML ドキュメントとして取り込むこともできます。

インターフェースは英語、簡体字中国語、日本語、韓国語、スペイン語、フランス語、アラビア語で利用できます。

## パフォーマンス

**100 万文字**、549 章の混在したドキュメントで、100 回連続して操作したときのフレームの処理時間：

| 操作 | P50 | P95 |
|---|---:|---:|
| ⌨️ 入力 | **5.06 ms** | 5.78 ms |
| ⌫ Backspace | **4.99 ms** | 5.55 ms |
| 🖱️ スクロール | **2.08 ms** | 4.14 ms |

120 Hz のディスプレイでは、1 フレームに 8.3 ms が与えられます。100 万文字のドキュメントの P95 でも、まだ余裕があります。

| | |
|---|---|
| macOS 版のダウンロード | 約 18 MB |
| Windows 版のインストーラー | 約 14 MB |
| ランタイム | WebView なし、Electron なし、バックグラウンドサービスなし |

<sub>Apple M5 Pro / 48 GiB、macOS 26.5、リリースビルド。測定方法と再現用のスクリプト：[docs/PERFORMANCE.md](docs/PERFORMANCE.md)。</sub>

## 機能

- **編集**: 見出し、番号付きリストと箇条書き、ToDo、引用、シンタックスハイライト付きのコードブロック、LaTeX の数式、表（セルの結合に対応）、コールアウト、段組み、画像、添付ファイル、カバー画像。`#`、`-`、`[]`、`>` などの Markdown のショートカットと、`/` のスラッシュメニュー。
- **バージョン履歴**: 保存時に過去の本文を自動で保持（既定 20 件、設定 › ドキュメントで 1〜30 件に変更可）。右のドロワーが日付順に並べ、選んだ版を本文の位置でそのまま読み取り専用プレビュー。追加・書き換えたブロックは色付き、復元は 1 クリック。大切な版には名前を付けられる。
- **整理**: ドキュメントのツリー、ピン留め、お気に入り、全文検索、ゴミ箱。どのドキュメントにも子ドキュメントを追加できます。親を削除すると配下のすべてのドキュメントもゴミ箱に移動します。
- **インポートとエクスポート**: Markdown フォルダー（Obsidian の画像埋め込みとコールアウトを含む）と Feishu（Lark）の DocxXML のインポート、Markdown と PDF へのエクスポート、または直接の印刷。Finder からホームやサイドバーのドキュメントへファイルをドラッグして取り込めます。Feishu や Web ページから貼り付けても、構造が保たれます。
- **ショートカット**: `⌘ /`（Windows では `Ctrl+/`）を押すと、すべて表示されます。どれも割り当てを変更できます。Windows では ⌘ の代わりに Ctrl を、⌥ の代わりに Alt を使います。アプリには、お使いのシステムのキーが表示されます。
- **テーマ**: Craft、Feishu、Notion、Obsidian の 4 つのスタイルを内蔵し、それぞれにダークのバリエーションがあります。CSS で自分のテーマを書くこともできます。[docs/THEMES.md](docs/THEMES.md) をご覧ください。

## コントリビューター

Quiet.md の開発に協力してくださったすべての方に感謝します。issue とプルリクエストを歓迎します。ビルド、テスト、コードの規約については [CONTRIBUTING.md](CONTRIBUTING.md) をご覧ください。

[![コントリビューター](https://raw.githubusercontent.com/iuxt/quiet-md/contributors-assets/docs/images/contributors.svg?v=1)](https://github.com/iuxt/quiet-md/graphs/contributors)

## 最近の更新

- **0.1.12**（11 月 14 日）: Finder や「このコンピューターのファイル」から、サイドバーのフォルダーや行のあいだへ直接ドラッグして取り込めるように。ドラッグ中はページ全体がドロップ先になります。ホームのカードを連続曲線の角に刷新、「Finder で開く」を追加、パンくずは「マイドキュメント」から始まり、ウィンドウの最小幅はノートの領域を確保、フルスクリーンではサイドバーが不透明に。フォルダー内で書類を作成すると固まることがある問題を修正。
- **0.1.11**（11 月 13 日）: ライブラリが本物のフォルダーになり、ファイルはタイトルで名前が付きます。以前のライブラリはバックアップを取ってから自動で移行します。表示言語・ライブラリの場所・クイックノートのショートカットを設定し、Obsidian などの Markdown アプリからノートを取り込める新しい初回起動。日本語・スペイン語・韓国語の表示、Markdown のディスプレイ数式、前回の読む位置への復帰、より速い起動と少ないメモリー使用量。
- **0.1.10**（11 月 10 日）: 新規作成メニューで文書形式を選択、幅の広い表の横スクロール、Markdown 表の列揃えの保存、長い入力欄でのカーソル追従に対応。
- **0.1.9**（11 月 8 日）: macOS の Cmd+Q で終了できない問題、Windows のウィンドウ操作ボタンが反応しない問題、背景色付きテキストの選択範囲が見えない問題を修正。
- **0.1.8**（11 月 9 日）: ローカル Markdown の直接編集、`.md` を保持するフォルダーのインポート、階層フォルダーとドラッグ操作・取り消しに対応。画像とプレビューのメモリ使用量を削減し、表の列幅変更とメニューを改善。初回起動時は対応するシステム言語を選択。実験的な Linux AppImage パッケージを追加。
- **0.1.7**（11 月 6 日）: 複数ウインドウの保存、競合からの復元、ファイルへの書き込みを改善しました。エクスポート時に読み取れるファイルの範囲を制限し、Markdown のインライン添付ファイルを保持します。Windows の小狼毫（Weasel）入力時に文字が削除される問題を修正しました。
- **0.1.6**（11 月 6 日）: ウインドウ切り替えと入力を改善し、表の最大幅を広げました。連続入力中も定期的に保存します。macOS では Option+Space でクイックノートを開けます。Windows では画像の貼り付け、PDF エクスポート、印刷に対応し、単語削除の動作を修正しました。
- **0.1.5**（11 月 5 日）: アプリの名前が Quiet.md になりました。ライブラリとノートは元の場所のままです。
  - Home から複数のドキュメントをまとめて管理できます。まとめて複製、移動、削除できます。
  - ゴミ箱を 1 回の操作で空にできます。矢印キーで挿入メニューのアイコンの間を移動できます。すべてのドキュメントを削除しても、空のドキュメントが作られなくなりました。
  - Windows: ショートカットと内蔵のガイドが Ctrl / Alt の表記になり、起動に失敗したときは理由を説明してログを残すようになりました。
- **0.1.4**（11 月 5 日）:
  - ダークモード: **Settings › Appearance** で System、Light、Dark を選べます。内蔵のテーマもカスタムのテーマも、すべてダークの見た目を持ちます。エクスポートと印刷はライトのままです。
- **0.1.3**（11 月 4 日）: macOS がダークモードのときも、サイドバーの文字が読めるようになりました。
- **0.1.2**（11 月 4 日）: macOS の標準のメニューとショートカット（Hide、Minimize、Zoom、Full Screen）に対応しました。最後のウインドウを閉じた後でも、Dock のアイコンをクリックするとウインドウが再び開きます。一部の中国語の文字が誤った字形で表示される問題を修正しました。
- **0.1.1**（11 月 3 日）: 初めての Windows x64 版のリリースです。ユーザーごとにインストールされ、アンインストールしてもノートは残ります。中国語と英語のインターフェースと、内蔵のガイドを磨き上げました。

各バージョンの詳しいリリースノートは [Releases](https://github.com/iuxt/quiet-md/releases) にあります。

## ライセンス

コードは [MIT](LICENSE) のもとでライセンスされています。サードパーティーのコード、フォント、アセットは [THIRD_PARTY.md](THIRD_PARTY.md) に記載しています。

次のものは MIT ライセンスの対象外で、フォークでは置き換える必要があります。

- `assets/icons/` にある 67 個の Nucleo アイコンは、Nucleo の商用ライセンスのもとにあります。単独で取り出したり再配布したりしないでください。
- 「Quiet.md」という名前と、アプリのアイコン。
