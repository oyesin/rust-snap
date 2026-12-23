use crate::capture::Frame;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSEvent, NSGraphicsContext, NSPanel, NSScreen, NSScreenSaverWindowLevel,
    NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_core_graphics::{CGContext, CGImage, CGInterpolationQuality};
use objc2_foundation::{NSPoint, NSRect};

define_class!(
    #[unsafe(super(NSView))]
    #[name = "RustSnapFrozenView"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Frame]
    struct FrozenView;
    impl FrozenView {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let Some(context) = NSGraphicsContext::currentContext() else { return };
            let cg = context.CGContext();
            let bounds = self.bounds();
            // NSView 默认左下原点，直接以 backing 像素绘制，无需翻转或二次缩放。
            CGContext::set_interpolation_quality(Some(&cg), CGInterpolationQuality::None);
            CGContext::draw_image(Some(&cg), bounds, Some(self.ivars()));
            CGContext::set_rgb_fill_color(Some(&cg), 0., 0., 0., 0.4);
            CGContext::fill_rect(Some(&cg), bounds);
        }
    }
);

define_class!(
    #[unsafe(super(NSPanel))]
    #[name = "RustSnapPanel"]
    #[thread_kind = MainThreadOnly]
    pub struct Panel;
    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }

        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _: Option<&objc2::runtime::AnyObject>) {
            crate::app::cancel(self.mtm());
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == 0x35 { crate::app::cancel(self.mtm()); }
        }
    }
);

pub fn create(mtm: MainThreadMarker, image: Frame) -> Result<Retained<Panel>, String> {
    // screens 首项为菜单栏所在的主显示器，mainScreen 可能跟随键盘焦点。
    let screen = NSScreen::screens(mtm)
        .firstObject()
        .ok_or("找不到主显示器")?;
    let frame = screen.frame();
    let pixels = screen.convertRectToBacking(frame).size;
    crate::check_dimensions(
        (
            pixels.width.round() as usize,
            pixels.height.round() as usize,
        ),
        (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
    )?;
    let bounds = NSRect::new(NSPoint::ZERO, frame.size);
    let view = FrozenView::alloc(mtm).set_ivars(image);
    // SAFETY: 对两个子类调用对应父类的指定初始化方法，窗口生命周期由 Retained 管理。
    let view: Retained<FrozenView> = unsafe { msg_send![super(view), initWithFrame: bounds] };
    let panel = Panel::alloc(mtm).set_ivars(());
    let panel: Retained<Panel> = unsafe {
        msg_send![super(panel),
        initWithContentRect: frame, styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        backing: NSBackingStoreType::Buffered, defer: false]
    };
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setHasShadow(false);
    panel.setBecomesKeyOnlyIfNeeded(false);
    panel.setHidesOnDeactivate(false);
    panel.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::FullScreenAuxiliary
            | Behavior::Stationary
            | Behavior::IgnoresCycle,
    );
    panel.setLevel(NSScreenSaverWindowLevel);
    panel.setContentView(Some(&view));
    Ok(panel)
}
