<p align="center">
  <img src="assets/RustSnap.svg" width="128" alt="RustSnap 图标" />
</p>

<h1 align="center">RustSnap</h1>

<p align="center">轻量的 macOS 原生截图工具，截图、标注、钉图，一步到位。</p>

<p align="center">
  <img src="https://img.shields.io/badge/macOS-14%2B-black?style=flat-square&logo=apple" alt="macOS 14+" />
  <img src="https://img.shields.io/badge/Rust-2024-DEA584?style=flat-square&logo=rust" alt="Rust 2024 Edition" />
</p>

<p align="center">
  <a href="https://github.com/oyesin/rust-snap/releases">下载</a> ·
  <a href="#安装">安装</a> ·
  <a href="#使用">使用</a> ·
  <a href="#开发">开发</a>
</p>

## 为什么是 RustSnap

只想截张图，没有其他多余功能影响。RustSnap 常驻菜单栏，用 Rust 和 macOS 原生框架构建，让截图、编辑和桌面参考随手可用。

## 功能亮点

- **快速截图**：快捷键唤起，自动识别窗口或自由框选，支持调整选区。
- **随手标注**：箭头、形状、画笔和文字，支持马赛克、黑色遮盖及撤销重做。
- **桌面钉图**：将截图悬浮在桌面，随时拖动、缩放，跨 Space 查看。
- **原生体验**：复制到剪贴板、保存 PNG、自定义快捷键，支持多显示器与 HiDPI。

## 安装

需要 **macOS 14 或更新版本**。

打开与 Mac 架构匹配的 DMG，将 `RustSnap.app` 拖入「应用程序」。当前自签名版本尚未获得 Apple 公证，macOS 可能会阻止打开。

首次截图前，请在「系统设置 → 隐私与安全性 → 屏幕与系统音频录制」中授权，然后重启应用。

## 使用

按 `Control + Shift + X` 开始截图，单击选择窗口或拖动框选区域。调整并标注后，可复制、保存，或点击「钉图」固定在桌面上。

### 常用快捷键

| 快捷键 | 操作 |
| --- | --- |
| `Control + Shift + X` | 开始截图（可在设置中修改） |
| `Enter` / 双击选区 | 复制截图（文字编辑时除外） |
| `Command + S` | 保存 PNG（文字编辑时需先确认文字） |
| `Command + Z` | 撤销 |
| `Command + Shift + Z` | 重做 |
| `Command + Enter` | 确认文字标注 |
| `Esc` | 取消当前编辑或截图 |
| `Command + W` | 关闭当前获得焦点的钉图 |

截图仅在手动触发时采集，每次处理一块显示器。遮盖密码等敏感内容时，请使用不透明的「遮盖」工具。

钉图支持拖动移动、滚动缩放，右键可复制、保存或关闭。截图快捷键可在菜单栏的设置中修改。

### 从源码构建

准备 Xcode Command Line Tools 和支持 Rust 2024 Edition 的稳定版 Rust，在项目目录执行：

```bash
brew install librsvg
./scripts/package-macos.sh
```

构建完成后，将 `dist/RustSnap.app` 拖入「应用程序」即可。

## 开发

使用 Rust 和 [objc2](https://github.com/madsmtm/objc2) 调用 ScreenCaptureKit、AppKit 和 Core Graphics，无需 WebView。

启动菜单栏应用：

```bash
cargo run -- --app
```

提交前运行：

```bash
cargo fmt --check
cargo check
cargo test
cargo clippy --all-targets -- -D warnings
```

截图权限、多显示器和界面交互需在 macOS 图形环境中手动验证。

## 贡献

欢迎通过 Issues 反馈问题或提出建议，也欢迎提交 Pull Request。报告问题时，请附上 macOS 版本、芯片型号和复现步骤，并移除截图或日志中的个人隐私。
