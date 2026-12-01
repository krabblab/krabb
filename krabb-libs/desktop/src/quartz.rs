//! The windows of the macOS session this process runs in, as the window server lists them.

use std::ffi::c_void;

use objc2_core_foundation::{CFDictionary, CFNumber, CFNumberType, CFString, CGRect};

use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGWindowBounds, kCGWindowLayer, kCGWindowName, kCGWindowOwnerName,
};

use crate::Window;

/// The visible application windows of this session, the one on top first.
///
/// Window titles need the Screen Recording permission; without it the program's name, which
/// the window server always gives, stands in for the title.
pub fn windows() -> Vec<Window> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;

    let Some(list) = CGWindowListCopyWindowInfo(options, 0) else {
        return Vec::new();
    };

    (0..list.count())
        .filter_map(|index| {
            // SAFETY: INDEX is within the list, whose entries are dictionaries it keeps alive.
            let entry = unsafe { list.value_at_index(index) }.cast::<CFDictionary>();

            // SAFETY: as above.
            unsafe { entry.as_ref() }.and_then(window)
        })
        .collect()
}

fn window(entry: &CFDictionary) -> Option<Window> {
    // SAFETY: the keys are the window server's own constants.
    let (layer, bounds, name, owner) =
        unsafe { (kCGWindowLayer, kCGWindowBounds, kCGWindowName, kCGWindowOwnerName) };

    // Menus, the Dock, and other system surfaces sit above the application layer.
    if number(entry, layer)? != 0 {
        return None;
    }

    let mut rect = CGRect::default();

    let bounds = value(entry, bounds)?.cast::<CFDictionary>();

    // SAFETY: the bounds entry is a dictionary, and RECT is valid to write.
    if !unsafe { CGRectMakeWithDictionaryRepresentation(bounds.as_ref(), &mut rect) } {
        return None;
    }

    let app = text(entry, owner).unwrap_or_default();
    let title = text(entry, name).filter(|title| !title.is_empty()).unwrap_or_else(|| app.clone());

    Some(Window {
        title,
        app,
        x: rect.origin.x as i32,
        y: rect.origin.y as i32,
        width: rect.size.width.max(0.0) as u32,
        height: rect.size.height.max(0.0) as u32,
    })
}

fn value(entry: &CFDictionary, key: &CFString) -> Option<*const c_void> {
    // SAFETY: KEY is a live string, and the dictionary keeps what it returns alive.
    let found = unsafe { entry.value((key as *const CFString).cast()) };

    (!found.is_null()).then_some(found)
}

fn number(entry: &CFDictionary, key: &CFString) -> Option<i32> {
    let found = value(entry, key)?.cast::<CFNumber>();
    let mut number = 0_i32;

    // SAFETY: the entry is a number, and NUMBER holds the type asked for.
    let read = unsafe {
        (*found).value(CFNumberType::IntType, (&mut number as *mut i32).cast::<c_void>())
    };

    read.then_some(number)
}

fn text(entry: &CFDictionary, key: &CFString) -> Option<String> {
    let found = value(entry, key)?.cast::<CFString>();

    // SAFETY: the entry is a string the dictionary keeps alive.
    Some(unsafe { (*found).to_string() })
}
