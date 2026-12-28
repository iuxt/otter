# 版本与发布

Otter 从 [GitHub Releases](https://github.com/iuxt/otter/releases) 分发安装包。发布脚本从 Git 提交生成更新日志，应用和 GitHub 读取同一份内容。

## 更新日志

创建草稿时，发布脚本从 GitHub 列出已公开的正式版，排除草稿和预发布版。`scripts/changelog.py` 在本次构建提交的历史中选取低于本次版本的最高正式版标签，从该标签之后到构建提交，按 `git log --no-merges --format=%s` 的顺序列出最近 100 条有效标题。

- 每条提交标题占一项，保留原语言。跳过 `Bump version to 2.0.8`、`Release 2.0.8` 等纯版本提交。像 `Release 2.0.8 with verified macOS DMG installers` 这样还描述了实际改动的标题会保留。单条标题经 Markdown 转义后最多 512 个字符。
- 「完整提交记录」链接指向两个版本的 GitHub 对比页。首次发布从全部历史中选取标题，链接指向该版本的提交列表。没有有效标题时仍提供链接。
- GitHub 正文在更新日志之后保留可选的补充说明和安装提示。工作流会自动读取 `docs/releases/<版本号>.md`。重跑时复用已有草稿正文，保留人工编辑。

在完整检出中运行 `python3 scripts/changelog.py` 可离线预览当前 `VERSION` 对应的日志，也可指定目标版本，如 `python3 scripts/changelog.py 2.0.9`。预览以本地标签为准，无法识别 GitHub 草稿状态。请先用 `git fetch --tags origin` 补齐标签。实际发布时若缺少上一个正式版标签，脚本会报错。

## 应用内检查更新

在「设置 → 关于」点击「检查更新」，Otter 才会请求 [最新正式版](https://api.github.com/repos/iuxt/otter/releases/latest)。应用按语义版本比较 `tag_name` 和构建时的 `CARGO_PKG_VERSION`，只提示更高的正式版本。检查不读取主分支的 `VERSION`，也不使用文档库的 Git 凭据。

发现更新时，应用从这次响应的 `body` 读取开头的「更新日志 / Changelog」列表，在更新按钮下逐条显示。点击「完整提交记录」可查看该版本的提交，点击「在 GitHub 上查看」可阅读补充说明和安装提示。旧版 Release 仍按纯文本摘要展示。

macOS 打包版在有对应架构的签名更新清单时显示「更新并重启」。点击后，Sparkle 获取清单并验证 EdDSA 签名、应用标识、版本号、安装包地址和大小，验证压缩包签名后解压。Otter 在开始更新和确认重启前都会尝试保存所有窗口。若存在未完成的编辑、保存冲突或其他阻塞操作，处理后需重新点击更新。系统仍可能要求授权。

各平台均可手动下载。点击「下载更新」或「手动下载」后，安装包先写入系统下载目录的临时文件，大小和 SHA-256 都与 GitHub API 的资产信息一致后才保留。遇到同名文件时自动加序号。用户可以在文件管理器中定位安装包，退出 Otter 再手动安装。下载期间可取消。SHA-256 校验用于确认下载完整性。

### GitHub Actions 的 macOS 代码签名

首次发布前，在仓库 **Settings → Secrets and variables → Actions → Repository secrets** 配置两项值。使用与本地构建相同的 Apple Development 身份，准备一份只含该身份及其私钥的加密 P12。

| Secret | 内容 |
|---|---|
| `MACOS_P12_BASE64` | 加密 P12 文件的 Base64 编码 |
| `MACOS_P12_PASSWORD` | P12 的原始密码 |

也可以在 macOS 上用已登录的 GitHub CLI 设置。将示例路径换成仓库外的 P12 路径，第二条命令在提示时输入密码。

```sh
base64 -i /path/to/development.p12 | gh secret set MACOS_P12_BASE64 --repo iuxt/otter
gh secret set MACOS_P12_PASSWORD --repo iuxt/otter
```

`main` 上的 `VERSION` 变动仍会自动发布。GitHub 托管的 macOS 任务在检查和编译后将 P12 导入临时钥匙串，签名期间用户钥匙串搜索列表只包含这个临时钥匙串。打包前先用 `codesign --dryrun` 对 Sparkle 的 `Downloader.xpc` 试签，确认能使用私钥且不改动缓存。试签通过后，用临时钥匙串中唯一有效的 Apple Development 身份签署两个架构的应用及 Sparkle 组件。

导入、试签和打包在同一步完成。导入后立即删除 P12 并清除两项 Secret 环境变量，步骤退出时删除临时钥匙串并恢复原搜索列表。发布任务按证书指纹和应用标识复核 ZIP、DMG 中的应用，恢复已有草稿时同样检查。凭据缺失、证书失效、身份不唯一或验签失败都会阻止发布。证书续期后要同步更新 Secret。手动 CI 验证仍使用 Ad Hoc 签名。

签名应用会公开证书中的姓名、邮箱等身份信息。Apple Development 适用于开发，工作流不做 Apple 公证，Gatekeeper 可能阻止下载的应用启动。面向公众分发时，Apple 推荐使用 [Developer ID 和公证](https://developer.apple.com/macos/distribution/)。参见 [GitHub 托管机器证书配置](https://docs.github.com/en/actions/how-tos/deploy/deploy-to-third-party-platforms/sign-xcode-applications)。

### macOS 更新签名

- 首次从没有 Sparkle 的版本升级需要手动安装一次。预览版、普通 Cargo 构建、Windows、Linux 和没有对应清单的 Release 仅提供手动安装。
- `scripts/release.sh` 用 `scripts/sparkle.sh` 下载并核对固定版本的 [Sparkle](https://sparkle-project.org/documentation/)，把框架、许可、`scripts/packaging/macos/sparkle.pub` 公钥和对应架构的清单地址写入应用。应用只在用户操作后检查或下载更新。设置空的 `SPARKLE_PUBLIC_KEY` 可在本地禁用打包集成。
- 在 GitHub 仓库 **Settings → Secrets and variables → Actions** 中将匹配的 Sparkle 私钥文件内容保存为仓库 Secret `SPARKLE_PRIVATE_KEY`。只在最终发布任务使用，勿提交私钥。未配置时工作流会提示仅支持手动安装。密钥不匹配或签名失败会停止发布。使用同一密钥的其他应用会受到私钥泄露的影响。
- 发布任务分别签署两个 macOS ZIP 和对应的 `appcast-macos-arm64.xml`、`appcast-macos-x86_64.xml`，验证完成后随正式版上传。清单固定应用标识为 `com.iuxt.otter`，安装包指向该版本的具体 tag。签名后不要修改文件。签名发布不会改变 Apple 公证状态。
- 在 macOS 本地生成签名资产时，先执行 `SPARKLE_DIR=$(scripts/sparkle.sh)` 和 `export SPARKLE_DIR`，再给下文准备或发布命令加上 `--sparkle`，仅为该命令设置 `SPARKLE_PRIVATE_KEY="$(cat "$key_file")"`。自定义公钥时，打包和发布必须使用相同的 `SPARKLE_PUBLIC_KEY`。

常规测试不联网。要验证真实下载，可运行 `cargo test --release -p otter live_github_download -- --ignored --nocapture`。它只在临时目录内下载、校验当前平台的最新包，测试结束后清理。

## 版本号与发布 tag

版本号记录在根目录 `VERSION`；`python3 scripts/version.py` 查询当前版本，`bump-major` / `bump-minor` / `bump-patch` 同步修改 `VERSION`、两个 `Cargo.toml` 和 `Cargo.lock`。

发布步骤：

1. 递增版本号。如有升级注意事项等补充说明，可写入 `docs/releases/<版本号>.md`。
2. 运行 `scripts/check.sh`，提交并推送到 `main`，保持工作区干净。
3. `main` 收到包含 `VERSION` 变动的推送后，`.github/workflows/release.yml` 校验版本文件，并构建和检查该次推送对应提交的六个安装包。
4. 打包成功后，发布任务为实际构建的提交创建 `v<版本号>` tag，校验安装包，再发布为正式 Release（`prerelease=false`）。已有 tag 只有指向同一提交时才会复用。发布前会重新比较已公开的正式版，补发旧版本时保留较新版本的 Latest 标记。

推送 tag、推送其他分支或向 `main` 推送未改动 `VERSION` 的提交，均不触发 Release 构建。CI 工作流保留手动验证入口。手动运行 Release 时选择 `main`，默认创建 tag 和验证过的草稿，勾选 `publish` 才公开。

发布任务中断后，可重跑失败的任务并复用原构建产物。[重跑会沿用原提交](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)。如果需要用修复后的工作流或脚本，且尚未创建该版本的 tag，修复合入 `main` 后手动运行 Release 即可，无需再改版本号。

同一 tag 和提交的草稿会校验已有资产，只补传缺失资产。已有完整草稿时，重新勾选 `publish` 运行会校验并公开草稿中的原安装包。已公开的 Release 和已有 tag 继续受保护。

### 创建 tag 时遇到 HTTP 403

发布任务默认使用 `GITHUB_TOKEN`。如果构建期间 `main` 前进，GitHub 为旧提交创建 tag 时可能要求 `Workflows: write`，尤其是两个提交的 `.github/workflows/` 有差异时。内置令牌无法获得这项权限。可在仓库 **Settings → Secrets and variables → Actions** 中添加 `RELEASE_TAG_TOKEN`。使用仅限 `iuxt/otter` 的 fine-grained PAT，授予 **Contents** 和 **Workflows** 的 **Read and write** 权限。该令牌仅用于创建缺失的 tag，Release 草稿、上传和公开仍使用内置令牌。[GitHub 创建引用权限](https://docs.github.com/en/rest/git/refs#create-a-reference)

已失败的旧运行会沿用原工作流。有仓库写权限的维护者可以先把缺失的版本 tag 推到失败运行实际构建的 SHA，再在该运行中选择 **Re-run failed jobs**，复用尚未过期的构建产物。下面的 `<build-sha>` 和 `<version>` 取自失败的运行。

```sh
git push origin <build-sha>:refs/tags/v<version>
```

## 安装包

Release 工作流生成以下安装包。

| 平台 | 安装包 |
|---|---|
| macOS Apple Silicon | `otter-<version>-macos-arm64-unsigned.dmg`、`otter-<version>-macos-arm64-unsigned.zip` |
| macOS Intel | `otter-<version>-macos-x86_64-unsigned.dmg`、`otter-<version>-macos-x86_64-unsigned.zip` |
| Windows x64 | `otter-<version>-windows-x64-setup.exe` |
| Linux x86_64 | `otter-<version>-x86_64.AppImage` |

macOS 手动安装可打开 DMG，把 Otter 拖入 Applications。应用内更新继续使用 ZIP。Release 工作流使用 Apple Development 签署两个架构的 Otter.app。为兼容现有更新客户端，ZIP 和 DMG 保留 `-unsigned` 文件名。DMG 本身和 Windows 安装包未签名。每个安装包附带 SHA-256 校验文件，共 12 项资产，带两份签名清单时共 14 项。校验文件用于检查下载完整性。macOS 和 Windows 可能显示系统安全提示。

各平台在打包前运行完整检查，发布任务复用同一提交的检查结果。发布任务创建 tag 和草稿、上传资产，然后逐项比较 GitHub 返回的资产名称、大小和 SHA-256。校验通过后公开为正式 Release，若没有更高版本则标记 Latest，再复核发布状态与资产信息。只有在恢复完整草稿且它与本次构建产物不同时，脚本才会回下载草稿原包。写权限集中在最终发布任务。

### 本地构建 macOS 安装包

```sh
brew install create-dmg
SIGNING_IDENTITY=- scripts/release.sh
# 以下两条用于在 Apple Silicon 上另外构建 Universal 版
rustup target add x86_64-apple-darwin
SIGNING_IDENTITY=- MACOS_TARGET=universal scripts/release.sh
```

默认输出到 `dist-release/`，用 `RELEASE_OUT` 可指定其他目录。单独构建 Intel 或 Apple Silicon 版时分别设置 `MACOS_TARGET=x86_64-apple-darwin` 或 `MACOS_TARGET=aarch64-apple-darwin`。Universal 版合并两个架构，调试符号按架构归档。现有 Sparkle 清单只发布单架构 ZIP，Universal 版使用手动更新。

使用 Developer ID 的 `scripts/package.sh [expected-version]` 只替换 `dist/Otter.app` 和本次版本的 DMG、校验文件。可选参数用于核对 `VERSION`。该脚本与 `scripts/package-windows.ps1` 都通过 Python 3 读取本次 Cargo 构建报告中的程序路径，支持自定义 `CARGO_TARGET_DIR`。

`scripts/release.sh` 和 `scripts/package.sh` 都调用 `scripts/dmg.py`。Homebrew 的 `create-dmg` 只创建可写镜像，缺少工具时改用 `hdiutil`。两条路径都复制 `Resources/dmg.svg` 到卷内的 `.background/install.svg`，用卷名 `Otter <version>` 和卷内文件信息更新 `Resources/dmg.DS_Store` 模板中的背景 Alias。构建无需 Finder 或 AppleScript。

脚本在临时目录中压缩镜像。使用 Developer ID 时还会签署、公证 DMG 并验证票据。随后只读挂载，检查应用签名、版本、快捷方式、背景和 Finder 布局，并让 macOS 实际解析 Alias。全部通过后才输出 DMG 和校验文件。重复构建保留相同布局，卷创建时间和签名等元数据可能使 SHA-256 不同。

## 本地准备与发布

`scripts/publish-github-release.py` 接收四个平台的安装包，要求文件名和当前版本一致。以下命令中的占位符需替换为实际产物路径。

```sh
python3 scripts/publish-github-release.py --dry-run <arm64-unsigned.zip> <intel-unsigned.zip> <windows-setup.exe> <linux.AppImage> <arm64-unsigned.dmg> <intel-unsigned.dmg>
python3 scripts/publish-github-release.py --prepare dist/test-assets <arm64-unsigned.zip> <intel-unsigned.zip> <windows-setup.exe> <linux.AppImage> <arm64-unsigned.dmg> <intel-unsigned.dmg>
```

`--dry-run` 只检查本地文件，不写文件、不联网；`--prepare` 按上述六个包在新的输出目录中生成 12 项资产，拒绝覆盖已有目录。仅在本地准备原有四个包时，可同时省略两个 DMG。有随包的 SHA-256 时先验证其内容。

选择本地发布时，应先停用自动 Release 工作流，避免争用同一个版本。安装并登录支持读取资产 SHA-256 的 `gh`，将版本提交推送到 `main`，保持工作区干净，再运行 `python3 scripts/version.py release` 创建并推送版本 tag。将 `--prepare` 改成 `--publish` 即可运行完整检查、上传并验证草稿、公开并复核资产信息。可选 `--draft` 保留已验证的草稿，`--notes docs/releases/<version>.md` 在自动生成的日志之后追加补充说明。

平台打包脚本仍支持系统代码签名和 macOS 公证；这些选项用于平台安装与分发。

## 验证

`scripts/check.sh` 覆盖版本一致性、发布脚本、核心与应用测试、示例库往返，以及普通和 devtools 构建的 Clippy。发布脚本测试使用临时安装包并模拟上传。可单独运行 `python3 scripts/test_dmg.py`，在 macOS 上会构建临时镜像，检查版本号长度变化、备用打包路径和错误布局拦截。各平台安装与卸载仍需在对应系统验证。

所有测试文档库放临时目录，通过 `OTTER_HOME` 指定；不读取或修改使用者的真实文档库。
