//! remora's icon in the macOS dock. macOS ignores a window's icon and takes the dock icon
//! from the app's bundle; remora is a bare program without one, so it would show the
//! generic one. This hands the dock the icon from `icon.rs`, as a PNG.

use std::ffi::c_void;

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject};

/// Call once the window exists, when the application object is set up. Does nothing when
/// a class is missing or the image cannot be made.
pub fn show_icon() {
    let size = 256;
    let Ok(png) = crate::shot::encode_png(&crate::icon::pixels(size), size, size) else {
        return;
    };
    let (Some(app), Some(data), Some(image)) = (
        AnyClass::get("NSApplication"),
        AnyClass::get("NSData"),
        AnyClass::get("NSImage"),
    ) else {
        return;
    };
    // SAFETY: the selectors and argument types are those AppKit and Foundation declare:
    // `+[NSData dataWithBytes:length:]` copies the bytes, `-[NSImage initWithData:]`
    // returns nil for data it cannot read, and the application keeps the image it is given.
    unsafe {
        let bytes: *mut AnyObject =
            msg_send![data, dataWithBytes: png.as_ptr() as *const c_void, length: png.len()];
        if bytes.is_null() {
            return;
        }
        let blank: *mut AnyObject = msg_send![image, alloc];
        let picture: *mut AnyObject = msg_send![blank, initWithData: bytes];
        if picture.is_null() {
            return;
        }
        let shared: *mut AnyObject = msg_send![app, sharedApplication];
        let _: () = msg_send![shared, setApplicationIconImage: picture];
    }
}
