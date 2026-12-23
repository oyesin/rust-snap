# RustSnap

面向 macOS 14+ 的 QQ 风格截图工具，优先支持 Apple Silicon。使用 Rust、objc2、ScreenCaptureKit 和 AppKit。

## 阶段 01 · 单次屏幕采集

已实现主显示器单次截图，待手动验证实机输出。区域框选、遮罩、标注、快捷键、复制和钉图尚未开发。

在项目根目录手动执行 `cargo run`。首次运行可能触发系统授权。请在「系统设置 → 隐私与安全性 → 屏幕与系统音频录制」（部分版本为「屏幕录制」）中允许相应终端或 IDE，重新打开后再试。

成功后程序打印项目根目录下 `screenshot.png` 的绝对路径和像素宽高，然后退出。已有同名文件时会停止，请先移走旧文件。图片仅保存在本地。

## 验证

- `cargo fmt --check`、`cargo check` 和 `cargo test` 均不会采集屏幕。
- 手动截图后运行 `sips -g pixelWidth -g pixelHeight screenshot.png` 检查 PNG。主显示器使用 1920×1080 点、2 倍缩放时，预期为 3840×2160 像素。程序按当前显示模式读取像素尺寸，不固定缩放倍数。

参考 [Apple ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager) 和 [objc2-screen-capture-kit 0.3.2](https://docs.rs/objc2-screen-capture-kit/0.3.2/objc2_screen_capture_kit/)。
