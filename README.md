<div align="center">
  <img src="assets/RustSnap.svg" width="96" alt="RustSnap 图标" />
  <h1>RustSnap</h1>
  <p>使用 Rust 构建的轻量级 macOS 原生截图工具。</p>
  <p>快速截图 · 图像标注 · 桌面钉图</p>
  <p><strong>macOS 14+</strong> · Rust · ScreenCaptureKit · AppKit</p>
</div>

RustSnap 将日常截图、编辑和钉图集中在一个菜单栏应用中。项目的初衷是提供一个专注于截图功能的独立工具，无需为了截图而运行大型社交应用。

## 功能特性

- **快速截图**：全局快捷键唤起截图，支持悬停识别窗口、单击选择全屏和手动框选。
- **精确选区**：显示实际像素尺寸，支持移动选区和八个方向的缩放控制点。
- **图像标注**：箭头、矩形、椭圆、自由画笔和多行文字，支持颜色、线宽、撤销和重做。
- **隐私处理**：马赛克与不透明黑色遮盖。
- **复制与保存**：一键复制到剪贴板，或通过原生保存窗口导出 PNG。
- **桌面钉图**：将截图悬浮在桌面上，支持拖动、缩放、复制、保存及跨 Space 显示。
- **多显示器与 HiDPI**：按鼠标所在屏幕截图，输出保持选区实际像素尺寸。
- **自定义快捷键**：通过原生设置窗口更改并保存截图快捷键。

## 安装

### 系统要求

- macOS 14 或更新版本（主要面向 Apple Silicon，已在 M3 Max 上开发和验证）。
- 仅从源码构建时需要 Xcode Command Line Tools、支持 Rust 2024 Edition 的稳定版 Rust 和用于生成图标的 `librsvg`。

### 从 DMG 安装

**当前自签名版尚未获得 Apple 公证。** macOS 可能会阻止打开应用。请仅使用来源可信的安装包。

1. 选择与 Mac 架构匹配的 DMG，将它和同名的 `.dmg.sha256` 文件放在同一目录。
2. 在该目录执行以下命令（以 0.1.0 的 Apple Silicon 版为例），确认结果为 `OK`。校验失败时请停止安装。

   ```bash
   shasum -a 256 -c RustSnap-v0.1.0-macos-arm64.dmg.sha256
   ```

3. 双击 DMG，将 `RustSnap.app` 拖到窗口中的 `Applications` 文件夹。若已有同名应用，先确认版本再决定是否替换。
4. 推出磁盘映像，从「应用程序」启动 RustSnap。

### 从源码构建

获取本仓库源码后，在项目目录执行：

```bash
brew install librsvg
./scripts/package-macos.sh
```

构建完成后，应用位于 `dist/RustSnap.app`。将其拖入「应用程序」文件夹，然后双击启动即可。RustSnap 会驻留在菜单栏，无需保持终端开启。

### 本地签名与版本升级

未设置 `RUSTSNAP_SIGNING_IDENTITY` 或将其设为 `-` 时，脚本使用本地临时签名（ad-hoc）。若要在多次构建中使用同一自签名身份，先查看钥匙串中已有的有效代码签名身份：

```bash
security find-identity -v -p codesigning
```

找到 `"RustSnap Code Signing"` 对应的行，将下面的占位符替换为名称前的 **40 位 SHA-1 指纹**。每次构建都使用同一个指纹。

```bash
RUSTSNAP_SIGNING_IDENTITY='替换为完整指纹' ./scripts/package-macos.sh
```

也可将变量设为 `'RustSnap Code Signing'`，脚本会按完整名称查找唯一有效的身份。签名需要钥匙串中已有的证书及对应私钥。变量为空、名称无法唯一匹配、签名或验证失败时，脚本会报错退出，保留原有应用包，不会回退到临时签名。

脚本保持 Bundle ID 为 `com.rustsnap.RustSnap`，签名后执行 `codesign --verify --strict`。比较两个版本时，核对打包日志中的签名指纹、`Identifier`、`Authority` 和 `designated =>`（designated requirement）。升级后仍需在本机验证屏幕录制授权是否保留。

### 本地制作 DMG

准备好上述构建环境和签名身份后运行：

```bash
./scripts/package-dmg.sh
```

脚本默认使用唯一的 `RustSnap Code Signing` 身份，也可用 `RUSTSNAP_SIGNING_IDENTITY` 指定该证书的完整指纹。它在临时目录中调用 `package-macos.sh`，拒绝临时签名，保留已有的 `dist/RustSnap.app`。签名成功后用系统自带的 `hdiutil` 创建只读压缩镜像并挂载验证。

输出为 `dist/RustSnap-v<版本>-macos-<架构>.dmg` 和同名的 `.dmg.sha256` 文件。版本来自 `Cargo.toml`，架构取自应用可执行文件。任一目标已存在时脚本会停止。脚本不会上传应用或提交公证。

### 首次授权

首次触发截图时，在「系统设置 → 隐私与安全性 → 屏幕与系统音频录制」中允许 RustSnap 访问屏幕（部分系统版本显示为「屏幕录制」）。授权后退出并重新启动应用。

## 使用方法

1. 点击菜单栏中的 RustSnap 图标，选择「截图」，或按默认快捷键 `Control + Shift + X`。
2. 移动鼠标选择窗口，单击确认；也可以拖动鼠标手动框选任意区域。
3. 根据需要调整选区、添加标注、遮盖敏感内容。
4. 复制、保存或点击「钉图」，将截图固定在桌面上。

### 常用快捷键

| 快捷键 | 操作 |
| --- | --- |
| `Control + Shift + X` | 开始截图（可自定义） |
| `Enter` / 双击选区 | 复制截图 |
| `Command + S` | 保存 PNG |
| `Command + Z` | 撤销 |
| `Command + Shift + Z` | 重做 |
| `Command + Enter` | 确认文字标注 |
| `Esc` | 取消当前编辑或截图 |
| `Command + W` | 关闭当前获得焦点的钉图 |

钉图可通过拖动调整位置、滚轮或触控板滚动调整大小。右键菜单提供复制、保存和关闭操作。

## 隐私与注意事项

- 应用启动时不会自动采集屏幕，仅在手动触发截图时进行采集。
- 截图编辑使用内存中的冻结画面，复制或保存时导出合成图像。
- 对密码、验证码等敏感信息，请使用不透明的「遮盖」工具，而非普通马赛克。
- 每次截图处理一块显示器，不支持一次框选跨越多个显示器的区域。

## 开发

RustSnap 使用 Rust 和 [objc2](https://github.com/madsmtm/objc2) 调用 macOS 原生框架，不依赖 WebView 构建界面。

- **ScreenCaptureKit**：屏幕图像采集。
- **AppKit**：菜单栏、截图遮罩、设置、文字输入和钉图窗口。
- **Core Graphics**：像素坐标计算、标注绘制与图像合成。

开发模式：

```bash
cargo run -- --app
```

命令行截图模式（截取主显示器并保存为 `screenshot.png`，已有同名文件时拒绝覆盖）：

```bash
cargo run
```

代码检查：

```bash
cargo fmt --check
cargo check
cargo test
cargo clippy --all-targets -- -D warnings
```

测试覆盖选区移动与缩放、HiDPI 坐标转换、标注和撤销重做、图像导出及钉图逻辑。真实截图、系统权限及多显示器交互仍需在 macOS 图形环境中进行手动验证。

## 反馈

如果遇到问题，欢迎通过 GitHub Issues 反馈，并尽可能附上 macOS 版本、芯片型号、复现步骤和错误信息。请勿上传包含个人隐私的截图或日志。
