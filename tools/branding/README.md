# Quiet.md 水獭图标

用 Icon Composer 打开 `AppIcon.icon` 调整底色、外观和图层顺序。编辑
`AppIcon.icon/Assets/` 中的七份 SVG 可以分别修改耳朵、头部、面部色块、脸颊、眼睛、鼻子和胡须点。
各层采用相同的 1024 × 1024 坐标系，图层中的渐变 ID 在整套图标内保持唯一。
macOS 负责裁切图标外框，图层本身不加圆角或留白。

## 同步导出

在 macOS 上安装 Cairo 后，从仓库根目录运行以下命令。只有重新绘制图标时才需要这些依赖。

```sh
python3 -m venv target/icon-tools
target/icon-tools/bin/pip install cairosvg pillow
target/icon-tools/bin/python tools/branding/export.py
```

`export.py` 按默认外观的图层顺序合成带圆角和留白的 `app-icon.svg`，同步更新
`assets/branding/` 中的应用 PNG、Windows ICO 和带蓝色 dev 丝带的预览版 PNG，
以及 Windows 安装向导的 BMP 和 `site/public/` 中的三个图标。单文件 SVG 也可独立编辑，再次导出会覆盖它。
如果在 Icon Composer 中使用图层位移或缩放，请将这些变换写入图层 SVG，保证各平台构图一致。

## macOS 打包

`scripts/release.sh` 和 `scripts/package.sh` 在签名前调用 `scripts/macos-icon.sh`。
使用 macOS 26 或更高版本的 SDK 且有 actool 时，会编译分层图标并生成
`Assets.car` 和 `AppIcon.icns`，最低系统版本仍为 macOS 13。
较旧的构建工具使用已导出的 PNG 生成多尺寸 ICNS。
预览版始终使用带 dev 丝带的图标，便于和正式版区分。
