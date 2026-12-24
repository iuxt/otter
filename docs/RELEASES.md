# 版本与发布

Otter 的所有平台都从 [GitHub Releases](https://github.com/iuxt/quiet-md/releases) 手动下载安装。应用内不检查、下载或安装新版本，也不显示升级后的更新日志卡片。版本说明维护在 `docs/releases/<版本号>.md`。

## 版本号与发布 tag

版本号记录在根目录 `VERSION`；`python3 scripts/version.py` 查询当前版本，`bump-major` / `bump-minor` / `bump-patch` 同步修改 `VERSION`、两个 `Cargo.toml` 和 `Cargo.lock`。

发布步骤：

1. 递增版本号，更新 `docs/releases/<版本号>.md`。
2. 运行 `scripts/check.sh`，提交并推送到 `main`，保持工作区干净。
3. `main` 收到包含 `VERSION` 变动的推送后，`.github/workflows/release.yml` 校验版本文件，并构建和检查该次推送对应提交的四个安装包。
4. 打包成功后，发布任务为实际构建的提交创建 `v<版本号>` tag，校验安装包，再发布为正式 Release（`prerelease=false`）并标记为 Latest。已有 tag 只有指向同一提交时才会复用。

推送 tag、推送其他分支或向 `main` 推送未改动 `VERSION` 的提交，均不触发 Release 构建。CI 工作流保留手动验证入口。手动运行 Release 时选择 `main`，默认创建 tag 和验证过的草稿，勾选 `publish` 才公开。

发布任务中断后，可重跑失败的任务并复用原构建产物。同一 tag 和提交的草稿会校验已有资产，只补传缺失资产。已有完整草稿时，重新勾选 `publish` 运行会校验并公开草稿中的原安装包。已公开的 Release 和已有 tag 继续受保护。

### 创建 tag 时遇到 HTTP 403

发布任务默认使用 `GITHUB_TOKEN`。如果构建期间 `main` 前进，GitHub 为旧提交创建 tag 时可能要求 `Workflows: write`，尤其是两个提交的 `.github/workflows/` 有差异时。内置令牌无法获得这项权限。可在仓库 **Settings → Secrets and variables → Actions** 中添加 `RELEASE_TAG_TOKEN`。使用仅限 `iuxt/quiet-md` 的 fine-grained PAT，授予 **Contents** 和 **Workflows** 的 **Read and write** 权限。该令牌仅用于创建缺失的 tag，Release 草稿、上传和公开仍使用内置令牌。[GitHub 创建引用权限](https://docs.github.com/en/rest/git/refs#create-a-reference)

已失败的旧运行会沿用原工作流。有仓库写权限的维护者可以先把缺失的版本 tag 推到失败运行实际构建的 SHA，再在该运行中选择 **Re-run failed jobs**，复用尚未过期的构建产物。下面的 `<build-sha>` 和 `<version>` 取自失败的运行。

```sh
git push origin <build-sha>:refs/tags/v<version>
```

## 安装包

当前安装包不需要付费开发者账号或平台证书：

| 平台 | 安装包 |
|---|---|
| macOS Apple Silicon | `otter-<version>-macos-arm64-unsigned.zip` |
| macOS Intel | `otter-<version>-macos-x86_64-unsigned.zip` |
| Windows x64 | `otter-<version>-windows-x64-setup.exe` |
| Linux x86_64 | `otter-<version>-x86_64.AppImage` |

macOS 使用 ad-hoc 签名，跳过 Apple 公证；Windows 安装包未签名。每个平台附带 SHA-256 校验文件，共 8 项资产。校验文件用于检查下载完整性。macOS 和 Windows 可能显示系统安全提示。

各平台在打包前运行完整检查，发布任务复用同一提交的检查结果。发布任务创建 tag 和草稿、上传资产，然后逐项比较 GitHub 返回的资产名称、大小和 SHA-256。校验通过后公开为正式 Release 并标记 Latest，再复核发布状态与资产信息。只有在恢复完整草稿且它与本次构建产物不同时，脚本才会回下载草稿原包。写权限集中在最终发布任务。

## 本地准备与发布

`scripts/publish-github-release.py` 接收四个平台的安装包，要求文件名和当前版本一致。以下路径需替换为实际产物：

```sh
python3 scripts/publish-github-release.py --dry-run <arm64-unsigned.zip> <intel-unsigned.zip> <windows-setup.exe> <linux.AppImage>
python3 scripts/publish-github-release.py --prepare dist/test-assets <arm64-unsigned.zip> <intel-unsigned.zip> <windows-setup.exe> <linux.AppImage>
```

`--dry-run` 只检查本地文件，不写文件、不联网；`--prepare` 在新的输出目录中生成 8 项资产，拒绝覆盖已有目录。有随包的 SHA-256 时先验证其内容。

选择本地发布时，应先停用自动 Release 工作流，避免争用同一个版本。安装并登录支持读取资产 SHA-256 的 `gh`，将版本提交推送到 `main`，保持工作区干净，再运行 `python3 scripts/version.py release` 创建并推送版本 tag。将 `--prepare` 改成 `--publish` 即可运行完整检查、上传并验证草稿、公开并复核资产信息。可选 `--draft` 保留已验证的草稿，`--notes docs/releases/<version>.md` 使用指定版本说明，省略时由 GitHub 生成。

平台打包脚本仍支持系统代码签名和 macOS 公证；这些选项用于平台安装与分发。

## 验证

`scripts/check.sh` 覆盖版本一致性、发布脚本、核心与应用测试、示例库往返，以及普通和 devtools 构建的 Clippy。发布脚本测试使用临时安装包并模拟上传；不发布真实 Release。各平台安装与卸载仍需在对应系统验证。

所有测试文档库放临时目录，通过 `OTTER_HOME` 指定；不读取或修改使用者的真实文档库。
