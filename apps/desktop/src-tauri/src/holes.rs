//! Holes in VS Code's view. The Code tab's VS Code is a native view above the page, so nothing the
//! page draws (a tooltip, a toast) can rise over it. Where the page draws something over VS Code's
//! area, its layer gets a mask with a hole there, and the page shows through. A hole marked as
//! taking clicks (a toast, with its buttons) also lets the clicks through to the page: VS Code's
//! view answers AppKit's hit test with nothing there, so the page under it gets the click. A hole
//! that does not (a tooltip) is only looked at, and clicks in it still reach VS Code.

/// Masks `wv` (of `size`, logical pixels) with `holes` cut out: rects (x, y, w, h, corner radius,
/// takes clicks: 1 or 0) relative to the view's top-left. No holes takes the mask off.
#[cfg(target_os = "macos")]
pub fn cut(wv: &tauri::Webview, size: (f64, f64), holes: Vec<[f64; 6]>) {
    use objc2::{msg_send, rc::Retained, runtime::AnyObject};
    use objc2_quartz_core::CALayer;

    let _ = wv.with_webview(move |pw| unsafe {
        let view = pw.inner() as *mut AnyObject;
        let Some(view) = view.as_ref() else { return };
        clicks::set(view, holes.iter().filter(|h| h[5] != 0.0).map(|h| [h[0], h[1], h[2], h[3]]).collect());
        if holes.is_empty() {
            let layer: Option<Retained<CALayer>> = msg_send![view, layer];
            if let Some(layer) = layer {
                layer.setMask(None);
            }
            return;
        }
        let _: () = msg_send![view, setWantsLayer: true];
        cut_layer(view, size, holes);
    });

    unsafe fn cut_layer(view: &AnyObject, size: (f64, f64), holes: Vec<[f64; 6]>) {
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        use objc2_core_graphics::CGMutablePath;
        use objc2_quartz_core::{kCAFillRuleEvenOdd, CAShapeLayer};

        let layer: Option<Retained<CALayer>> = unsafe { msg_send![view, layer] };
        let Some(layer) = layer else { return };
        let flipped: bool = unsafe { msg_send![view, isFlipped] };
        let (w, h) = size;
        let path = CGMutablePath::new();
        let rect = |x: f64, y: f64, w: f64, h: f64| CGRect::new(CGPoint::new(x, y), CGSize::new(w, h));
        unsafe {
            CGMutablePath::add_rect(Some(&path), std::ptr::null(), rect(0.0, 0.0, w, h));
            for [x, y, hw, hh, r, _] in holes {
                let y = if flipped { y } else { h - y - hh };
                let r = r.min(hw / 2.0).min(hh / 2.0).max(0.0);
                CGMutablePath::add_rounded_rect(Some(&path), std::ptr::null(), rect(x, y, hw, hh), r, r);
            }
        }
        let mask = CAShapeLayer::new();
        mask.setFrame(rect(0.0, 0.0, w, h));
        mask.setPath(Some(&path));
        mask.setFillRule(unsafe { kCAFillRuleEvenOdd });
        unsafe { layer.setMask(Some(&mask)) };
    }
}

/// The holes that let clicks through, per view, and the hit test that honours them.
#[cfg(target_os = "macos")]
mod clicks {
    use objc2::{
        ffi, msg_send,
        runtime::{AnyClass, AnyObject, Imp, Sel},
        sel,
    };
    use objc2_core_foundation::{CGPoint, CGRect};
    use std::sync::{Mutex, OnceLock};

    /// View (by address) → its click-through rects (x, y, w, h from its top-left).
    static HOLES: Mutex<Vec<(usize, Vec<[f64; 4]>)>> = Mutex::new(Vec::new());
    /// The class whose `hitTest:` was added, and the one above it that answers otherwise. None
    /// when it could not be added: the holes are then only looked at, as before.
    static HOOK: OnceLock<Option<(usize, usize)>> = OnceLock::new();

    /// Records `view`'s click-through holes, hooking its class's hit test the first time.
    pub(super) fn set(view: &AnyObject, rects: Vec<[f64; 4]>) {
        let key = view as *const AnyObject as usize;
        {
            let mut all = HOLES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            all.retain(|(k, _)| *k != key);
            if rects.is_empty() {
                return;
            }
            all.push((key, rects));
        }
        HOOK.get_or_init(|| unsafe { hook(view) });
    }

    /// Adds `hitTest:` to the webview class made by wry (the one just under WKWebView), which does
    /// not define it, so every other view of that class keeps WKWebView's own answer.
    unsafe fn hook(view: &AnyObject) -> Option<(usize, usize)> {
        let wk = AnyClass::get(c"WKWebView")?;
        let mut cls = view.class();
        loop {
            let up = cls.superclass()?;
            if std::ptr::eq(up, wk) {
                break;
            }
            cls = up;
        }
        let imp: Imp = unsafe {
            std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, CGPoint) -> *mut AnyObject, Imp>(hit_test)
        };
        let added = unsafe {
            ffi::class_addMethod(cls as *const AnyClass as *mut AnyClass, sel!(hitTest:), imp, c"@@:{CGPoint=dd}".as_ptr())
        };
        added.as_bool().then_some((cls as *const AnyClass as usize, wk as *const AnyClass as usize))
    }

    /// Nothing where a hole lets clicks through, so AppKit looks further down: at the page.
    unsafe extern "C-unwind" fn hit_test(this: *mut AnyObject, _cmd: Sel, point: CGPoint) -> *mut AnyObject {
        let Some(&Some((_, up))) = HOOK.get() else { return std::ptr::null_mut() };
        // SAFETY: AppKit calls this on a live view; `up` is WKWebView, a class that lives forever.
        let (this, up) = unsafe { (&*this, &*(up as *const AnyClass)) };
        if unsafe { through(this, point) } {
            return std::ptr::null_mut();
        }
        unsafe { msg_send![super(this, up), hitTest: point] }
    }

    /// Whether `point` (in the superview's coordinates, as AppKit gives it) falls in a hole of `this`.
    unsafe fn through(this: &AnyObject, point: CGPoint) -> bool {
        let key = this as *const AnyObject as usize;
        let rects = {
            let all = HOLES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match all.iter().find(|(k, _)| *k == key) {
                Some((_, r)) => r.clone(),
                None => return false,
            }
        };
        let sup: *mut AnyObject = unsafe { msg_send![this, superview] };
        if sup.is_null() {
            return false;
        }
        let p: CGPoint = unsafe { msg_send![this, convertPoint: point, fromView: sup] };
        let b: CGRect = unsafe { msg_send![this, bounds] };
        let flipped: bool = unsafe { msg_send![this, isFlipped] };
        let x = p.x - b.origin.x;
        let y = if flipped { p.y - b.origin.y } else { b.size.height - (p.y - b.origin.y) };
        rects.iter().any(|[hx, hy, hw, hh]| x >= *hx && x < hx + hw && y >= *hy && y < hy + hh)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn cut(_wv: &tauri::Webview, _size: (f64, f64), _holes: Vec<[f64; 6]>) {}
