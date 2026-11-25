//! The which-key sheet: one borderless, non-activating `NSPanel` holding a
//! single label. Layout is plain monospaced text built by `compose`, so the
//! AppKit side is one attributed string and one frame. Rows that carry a
//! command are clickable: the content view maps a click back through the
//! layout `compose` used and emits `PlatformEvent::Command`.

use std::cell::RefCell;
use std::rc::Weak;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSFont, NSFontAttributeName, NSFontWeightBold,
    NSFontWeightRegular, NSForegroundColorAttributeName, NSPanel, NSStatusWindowLevel, NSTextField,
    NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
use objc2_foundation::{
    NSAttributedString, NSAttributedStringKey, NSDictionary, NSMutableAttributedString,
    NSObjectProtocol, NSString,
};
use tatami_core::sheet::{COLORS, Layout, Style, compose};
use tatami_core::{MonitorInfo, OverlayContent, PlatformEvent};

use crate::Shared;

const FONT_SIZE: CGFloat = 13.0;
/// A list is read line by line; the same size as the sheet (16 was too
/// big on a desk of four monitors), it is the layout that differs.
const LIST_FONT_SIZE: CGFloat = 13.0;
const PAD: CGFloat = 12.0;
const BOTTOM_GAP: CGFloat = 24.0;
/// Horizontal padding an `NSTextField` label puts before its text.
const TEXT_INSET: CGFloat = 2.0;

type Attrs = Retained<NSDictionary<NSAttributedStringKey, AnyObject>>;

/// What a click needs: the layout `compose` used, each row's command, and
/// where the text sits in the view.
#[derive(Default)]
struct Hits {
    layout: Layout,
    commands: Vec<Vec<String>>,
    /// The text's top-left corner, in view coordinates (bottom-left origin).
    top_left: CGPoint,
    line_h: CGFloat,
    char_w: CGFloat,
}

impl Hits {
    fn command_at(&self, p: CGPoint) -> Option<Vec<String>> {
        let (dx, dy) = (p.x - self.top_left.x, self.top_left.y - p.y);
        if dx < 0.0 || dy < 0.0 || self.line_h <= 0.0 || self.char_w <= 0.0 {
            return None;
        }
        let i = self
            .layout
            .row_at((dy / self.line_h) as usize, (dx / self.char_w) as usize)?;
        self.commands.get(i).filter(|c| !c.is_empty()).cloned()
    }
}

struct ViewIvars {
    shared: Weak<Shared>,
    hits: RefCell<Hits>,
}

define_class!(
    // SAFETY: NSView has no subclassing requirements; no `Drop` impl.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "TatamiSheetView"]
    #[ivars = ViewIvars]
    struct SheetView;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for SheetView {}

    impl SheetView {
        // SAFETY: matches `- (NSView *)hitTest:(NSPoint)point`.
        // The label is a control and would track the click itself; the sheet takes them all.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, p: CGPoint) -> Option<Retained<NSView>> {
            let f = self.frame();
            let inside = p.x >= f.origin.x
                && p.y >= f.origin.y
                && p.x < f.origin.x + f.size.width
                && p.y < f.origin.y + f.size.height;
            inside.then(|| self.retain().into_super())
        }

        // SAFETY: matches `- (BOOL)acceptsFirstMouse:(NSEvent *)event`.
        // The panel is never key, so every click is a "first" click.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // SAFETY: matches `- (void)mouseDown:(NSEvent *)event`.
        // Swallowed so it does not travel up the responder chain; the click acts on mouse-up.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        // SAFETY: matches `- (void)mouseUp:(NSEvent *)event`.
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            let iv = self.ivars();
            // Clone out of the borrow: the sink may re-render the sheet.
            let cmd = iv.hits.borrow().command_at(p);
            if let (Some(cmd), Some(sh)) = (cmd, iv.shared.upgrade()) {
                sh.emit(PlatformEvent::Command(cmd));
            }
        }
    }
);

impl SheetView {
    fn new(mtm: MainThreadMarker, shared: Weak<Shared>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ViewIvars {
            shared,
            hits: RefCell::default(),
        });
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(10.0, 10.0));
        // SAFETY: NSView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

/// One monospaced size and its five styles.
struct Type {
    font: Retained<NSFont>,
    attrs: [Attrs; 5],
}

impl Type {
    fn new(size: CGFloat) -> Self {
        // SAFETY: reading immutable framework constants.
        let (regular, bold) = unsafe { (NSFontWeightRegular, NSFontWeightBold) };
        let font = NSFont::monospacedSystemFontOfSize_weight(size, regular);
        let bold = NSFont::monospacedSystemFontOfSize_weight(size, bold);
        let attrs = [0, 1, 2, 3, 4].map(|i| {
            attrs(
                if i == Style::Title as usize {
                    &bold
                } else {
                    &font
                },
                COLORS[i],
            )
        });
        Self { font, attrs }
    }
}

struct Sheet {
    panel: Retained<NSPanel>,
    view: Retained<SheetView>,
    label: Retained<NSTextField>,
    sheet_type: Type,
    list_type: Type,
}

pub(crate) struct Overlay {
    shared: Weak<Shared>,
    sheet: Option<Sheet>,
    last: Option<(OverlayContent, MonitorInfo)>,
}

impl Overlay {
    pub(crate) fn new(shared: Weak<Shared>) -> Self {
        Self {
            shared,
            sheet: None,
            last: None,
        }
    }

    pub(crate) fn show(
        &mut self,
        mtm: MainThreadMarker,
        content: Option<&OverlayContent>,
        monitor: &MonitorInfo,
    ) {
        let Some(content) = content else {
            if self.last.take().is_some()
                && let Some(s) = &self.sheet
            {
                s.panel.orderOut(None);
            }
            return;
        };
        if self
            .last
            .as_ref()
            .is_some_and(|(c, m)| c == content && m == monitor)
        {
            return;
        }
        let sheet = self
            .sheet
            .get_or_insert_with(|| Sheet::new(mtm, self.shared.clone()));
        sheet.render(content, monitor);
        self.last = Some((content.clone(), monitor.clone()));
    }
}

fn attrs(font: &NSFont, (r, g, b): (f64, f64, f64)) -> Attrs {
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0);
    // SAFETY: reading immutable framework constants.
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let vals: [&AnyObject; 2] = [font.as_ref(), color.as_ref()];
    NSDictionary::from_slices(&keys, &vals)
}

impl Sheet {
    fn new(mtm: MainThreadMarker, shared: Weak<Shared>) -> Self {
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(10.0, 10.0));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setLevel(NSStatusWindowLevel + 1);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        // Clickable but never key: borderless panels refuse key status, and the
        // non-activating mask keeps a click from activating us.
        panel.setIgnoresMouseEvents(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setMovable(false);
        debug_assert!(!panel.canBecomeKeyWindow());
        panel.setHasShadow(true);
        panel.setOpaque(false);
        // Our app is never active; the default would hide the panel at once.
        panel.setHidesOnDeactivate(false);
        // A little see-through, so the sheet sits on the desk instead of
        // covering it; the text stays legible on anything behind it.
        panel.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
            0.11, 0.11, 0.13, 0.84,
        )));
        // SAFETY: we hold the only strong reference; AppKit must not release it on close.
        unsafe { panel.setReleasedWhenClosed(false) };

        let label = NSTextField::labelWithAttributedString(&NSAttributedString::new(), mtm);
        label.setEditable(false);
        label.setSelectable(false);
        label.setBezeled(false);
        label.setDrawsBackground(false);
        let view = SheetView::new(mtm, shared);
        panel.setContentView(Some(&view));
        view.addSubview(&label);

        Self {
            panel,
            view,
            label,
            sheet_type: Type::new(FONT_SIZE),
            list_type: Type::new(LIST_FONT_SIZE),
        }
    }

    fn render(&self, content: &OverlayContent, monitor: &MonitorInfo) {
        let vis = monitor.visible;
        let Type { font, attrs } = if content.list {
            &self.list_type
        } else {
            &self.sheet_type
        };
        let char_w = font.maximumAdvancement().width.max(1.0);
        let line_h = font.ascender() - font.descender() + font.leading();
        let cols_chars = ((vis.w * 0.9 - 2.0 * PAD) / char_w).max(1.0) as usize;
        // A third of the screen (half for a list), minus the header line.
        let share = if content.list { 2.0 } else { 3.0 };
        let max_rows = ((vis.h / share / line_h.max(1.0)) as usize).saturating_sub(1);

        let text = NSMutableAttributedString::new();
        let (runs, layout) = compose(content, cols_chars, max_rows);
        for (style, s) in runs {
            // SAFETY: the attributes map NSAttributedStringKeys to an NSFont and an NSColor,
            // the value types those keys require.
            let run = unsafe {
                NSAttributedString::initWithString_attributes(
                    NSAttributedString::alloc(),
                    &NSString::from_str(&s),
                    Some(&attrs[style as usize]),
                )
            };
            text.appendAttributedString(&run);
        }
        self.label.setAttributedStringValue(&text);
        self.label.sizeToFit();
        let size = self.label.frame().size;
        self.label.setFrameOrigin(CGPoint::new(PAD, PAD));
        *self.view.ivars().hits.borrow_mut() = Hits {
            // The label insets its text horizontally by the cell's padding.
            top_left: CGPoint::new(PAD + TEXT_INSET, PAD + size.height),
            line_h: size.height / layout.lines() as CGFloat,
            char_w,
            commands: content.rows.iter().map(|r| r.command.clone()).collect(),
            layout,
        };

        let (w, h) = (size.width + 2.0 * PAD, size.height + 2.0 * PAD);
        // AX frames are top-left based; AppKit's origin is the primary display's bottom-left.
        let main_h = CGDisplayBounds(CGMainDisplayID()).size.height;
        let x = vis.x + (vis.w - w) / 2.0;
        let y = main_h - (vis.y + vis.h) + BOTTOM_GAP;
        self.panel
            .setFrame_display(CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)), true);
        self.panel.orderFrontRegardless();
    }
}
