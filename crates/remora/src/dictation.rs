//! macOS dictation into remora's window (#125).
//!
//! macOS starts dictation only in a view that says where its insertion point is. winit
//! 0.30's view answers `selectedRange` with `{NSNotFound, 0}`, "no insertion point", so
//! pressing Fn Fn did nothing at all, while composed keys still came through. This puts the
//! insertion point at the start of an empty text, `{0, 0}`, the one change that made the
//! whole dictation arrive (seen on a Mac with a patched winit, decision 86). The words
//! still go through winit's own input method events; nothing else is replaced. When winit
//! answers this itself, this file goes.

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::sel;

/// `NSRange`, as the Objective-C runtime returns it: two machine words.
#[repr(C)]
struct Range {
    location: usize,
    length: usize,
}

extern "C" fn selected_range(_view: *mut AnyObject, _cmd: Sel) -> Range {
    Range {
        location: 0,
        length: 0,
    }
}

/// Call once the window exists: winit registers its view class with the first window.
/// Does nothing when winit's class or method is not there (another winit).
pub fn let_dictation_in() {
    let Some(class) = AnyClass::get("WinitView") else {
        return;
    };
    let Some(method) = class.instance_method(sel!(selectedRange)) else {
        return;
    };
    type Answer = extern "C" fn(*mut AnyObject, Sel) -> Range;
    // SAFETY: the method returns an NSRange and takes no arguments besides self and _cmd,
    // which is exactly the signature above; the runtime calls it as such.
    unsafe {
        method.set_implementation(std::mem::transmute::<Answer, Imp>(selected_range));
    }
}
