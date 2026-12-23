# RustSnap

面向 macOS 14+ 的截图工具，优先支持 Apple Silicon。使用 Rust、objc2、ScreenCaptureKit 和 AppKit。当前开发到阶段 02，仅支持主显示器。

## 阶段 01 · 单次截图

在项目根目录执行 `cargo run`。成功后保存 `screenshot.png`，打印绝对路径和像素宽高，然后退出。已有同名文件时会拒绝覆盖，请先移走旧文件。

可用 `sips -g pixelWidth -g pixelHeight screenshot.png` 核对像素尺寸。阶段 01 已在 M3 Max Mac 上验证过 3840×2160 输出及拒绝覆盖。程序从当前显示模式读取像素尺寸。

## 阶段 02 · 菜单栏与冻结遮罩

执行 `cargo run -- --app`，保持终端运行。菜单栏会出现 RustSnap，启动时不采集桌面。

- 在其他应用中按 **Control + Shift + X**，或选择菜单栏的「截图」。
- 采集完成后，主显示器显示冻结画面和 40% 不透明度的黑色遮罩。图像仅驻留内存，不读写 `screenshot.png`。
- 按 **Esc** 关闭遮罩并释放画面。应用继续常驻，选择「退出」结束进程。

全局快捷键通过 Carbon 的 `RegisterEventHotKey` 独占注册，不全局监听普通按键。注册失败时会在终端显示错误和 OSStatus 并退出。请检查快捷键冲突或是否已运行另一实例。

首次触发采集时，系统可能要求授权。在「系统设置 → 隐私与安全性 → 屏幕与系统音频录制」（部分版本为「屏幕录制」）中允许启动程序的终端或 IDE，重新打开后再试。采集失败时请查看终端提示，应用会恢复等待状态。

### 实现

- `app.rs` 在主线程运行 AppKit 事件循环，管理菜单和 `Idle → Capturing → OverlayVisible → Idle`。仅空闲时接受请求，按会话编号丢弃过期结果。
- `hotkey.rs` 注册、识别并释放指定组合键。
- `capture.rs` 复用 ScreenCaptureKit 单次截图接口，返回持有所有权的 CGImage。只有命令行模式进行 PNG 编码和文件保存。
- `overlay.rs` 使用无边框 NSPanel 和 NSView。按主屏完整逻辑区域创建窗口，核对实际 backing 像素与图像尺寸后绘制。尺寸不一致时放弃本次显示，可在显示模式稳定后重试。

尚未实现鼠标框选、裁剪、标注或钉图。

## 验证

`cargo fmt --check`、`cargo check`、`cargo test` 和 `cargo build` 不会采集屏幕。单元测试覆盖尺寸校验、连续 10 轮会话的重复触发、取消后迟到的结果和失败重试。

### 手动验收

1. 启动应用模式，确认无自动截图。切换到其他应用，在有动态内容的页面按快捷键，确认画面冻结。
2. 检查菜单栏、Dock 和四角是否全部覆盖，细小文字是否清晰，画面是否正向且无拉伸或偏移。
3. 采集期间和遮罩显示时重复按快捷键，确认一次 Esc 即可返回实时桌面。连续唤起并取消 10 次，检查有无残留窗口、叠加变暗或持续内存增长。
4. 用菜单「截图」再次测试，按 Esc 后选择「退出」，确认终端返回且可以重新启动。确认原有 PNG 未被修改。
5. 如需回归命令行模式，先移走原 PNG，再执行 `cargo run` 检查尺寸，重复执行确认拒绝覆盖。

参考 [Apple SCScreenshotManager](https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager)、[NSScreen.screens](https://developer.apple.com/documentation/appkit/nsscreen/screens)、[NSPanel](https://developer.apple.com/documentation/appkit/nspanel)、macOS SDK 的 HIToolbox/CarbonEvents.h 和 CarbonEventsCore.h，以及 [objc2-screen-capture-kit 0.3.2](https://docs.rs/objc2-screen-capture-kit/0.3.2/objc2_screen_capture_kit/)。
