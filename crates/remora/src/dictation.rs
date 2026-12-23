//! macOS dictation into remora's window (#125).
//!
//! macOS starts dictation only in a view that says where its insertion point is. winit
//! 0.30's view answers `selectedRange` with `{NSNotFound, 0}`, "no insertion point", so
//! pressing Fn Fn did nothing at all, while composed keys still came through. This puts the
//! insertion point at the start of an empty text, `{0, 0}`, the one change that made the
//! first part of dictation arrive (seen on a Mac with a patched winit, decision 86). Words
//! that dictation inserts without marking them first, winit drops; `insert_text` below marks
//! them. The words still go through winit's own input method events. When winit does both
//! itself, this file goes.

use std::cell::Cell;
use std::sync::OnceLock;

use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{msg_send, sel};

/// `NSRange`, as the Objective-C runtime returns it: two machine words.
#[repr(C)]
#[derive(Clone, Copy)]
struct Range {
    location: usize,
    length: usize,
}

// SAFETY: the layout is that of NSRange, `{_NSRange=QQ}`.
unsafe impl Encode for Range {
    const ENCODING: Encoding =
        Encoding::Struct("_NSRange", &[Encoding::ULongLong, Encoding::ULongLong]);
}
unsafe impl RefEncode for Range {
    const ENCODING_REF: Encoding = Encoding::Pointer(&<Self as Encode>::ENCODING);
}

extern "C" fn selected_range(_view: *mut AnyObject, _cmd: Sel) -> Range {
    Range {
        location: 0,
        length: 0,
    }
}

/// winit's own `insertText:replacementRange:`, kept to call after the change below.
static INSERT_TEXT: OnceLock<Imp> = OnceLock::new();

/// winit's own `keyDown:`.
static KEY_DOWN: OnceLock<Imp> = OnceLock::new();

thread_local! {
    /// True while winit handles a key. Its text comes through `insertText:` too, and winit
    /// types it from the key event itself, so marking it as well would type it twice.
    static IN_KEY: Cell<bool> = const { Cell::new(false) };
}

extern "C" fn key_down(view: *mut AnyObject, cmd: Sel, event: *mut AnyObject) {
    IN_KEY.with(|k| k.set(true));
    if let Some(original) = KEY_DOWN.get() {
        type Original = extern "C" fn(*mut AnyObject, Sel, *mut AnyObject);
        // SAFETY: `keyDown:` takes one NSEvent, as `Original` says.
        unsafe { std::mem::transmute::<Imp, Original>(*original)(view, cmd, event) };
    }
    IN_KEY.with(|k| k.set(false));
}

/// winit commits inserted text only when marked text came first. Dictation may insert its
/// words straight away, and winit then drops them. So with no marked text, mark the words
/// first; winit's own method then commits them.
extern "C" fn insert_text(view: *mut AnyObject, cmd: Sel, text: *mut AnyObject, replace: Range) {
    // SAFETY: `view` is the WinitView the runtime called; both messages exist on it with
    // these signatures (NSTextInputClient).
    unsafe {
        let marked: Bool = msg_send![view, hasMarkedText];
        if !marked.as_bool() && !IN_KEY.with(Cell::get) {
            let none = Range {
                location: 0,
                length: 0,
            };
            let _: () = msg_send![view, setMarkedText: text, selectedRange: none, replacementRange: replace];
        }
        if let Some(original) = INSERT_TEXT.get() {
            type Original = extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, Range);
            std::mem::transmute::<Imp, Original>(*original)(view, cmd, text, replace);
        }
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
    let Some(key) = class.instance_method(sel!(keyDown:)) else {
        return;
    };
    type Key = extern "C" fn(*mut AnyObject, Sel, *mut AnyObject);
    // SAFETY: same as above, for `keyDown:`.
    unsafe {
        let original = key.set_implementation(std::mem::transmute::<Key, Imp>(key_down));
        let _ = KEY_DOWN.set(original);
    }
    let Some(insert) = class.instance_method(sel!(insertText:replacementRange:)) else {
        return;
    };
    type Insert = extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, Range);
    // SAFETY: same as above, for `insertText:replacementRange:`.
    unsafe {
        let original = insert.set_implementation(std::mem::transmute::<Insert, Imp>(insert_text));
        let _ = INSERT_TEXT.set(original);
    }
}
