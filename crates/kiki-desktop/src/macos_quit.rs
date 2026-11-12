//! Route AppKit's cancellable termination request into Tauri's Quit event.
use std::cell::OnceCell;
use std::ffi::{c_char, c_void};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};

type Object = *mut c_void;
type Selector = *const c_void;
#[cfg(target_arch = "aarch64")]
type ObjcBool = bool;
#[cfg(target_arch = "x86_64")]
type ObjcBool = i8;
type TerminationMethod = extern "C" fn(Object, Selector, Object) -> usize;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Object;
    fn object_getClass(object: Object) -> Object;
    fn sel_registerName(name: *const c_char) -> Selector;
    fn objc_msgSend(receiver: Object, selector: Selector) -> Object;
    fn class_getInstanceMethod(class: Object, selector: Selector) -> Object;
    fn class_addMethod(
        class: Object,
        selector: Selector,
        implementation: TerminationMethod,
        types: *const c_char,
    ) -> ObjcBool;
}

unsafe extern "C" {
    fn pthread_main_np() -> std::ffi::c_int;
}

thread_local! {
    static REQUEST_QUIT: OnceCell<Box<dyn Fn()>> = OnceCell::new();
}

pub(crate) fn install(request_quit: impl Fn() + 'static) -> io::Result<()> {
    // SAFETY: pthread_main_np takes no arguments and can run on any thread.
    if unsafe { pthread_main_np() } != 1 {
        return Err(io::Error::other(
            "AppKit Quit installation requires the main thread",
        ));
    }

    // SAFETY: Tauri setup runs after Tao installs the NSApplication delegate.
    // The two messages are nullary Objective-C methods returning object pointers.
    // We add only the absent delegate method with the AppKit SDK's signature
    // (NSUInteger return, self, selector and NSApplication sender).
    unsafe {
        let application_class = objc_getClass(c"NSApplication".as_ptr());
        if application_class.is_null() {
            return Err(io::Error::other(
                "AppKit NSApplication class is unavailable",
            ));
        }
        let app = objc_msgSend(
            application_class,
            sel_registerName(c"sharedApplication".as_ptr()),
        );
        let delegate = objc_msgSend(app, sel_registerName(c"delegate".as_ptr()));
        let expected = objc_getClass(c"TaoAppDelegateParent".as_ptr());
        if delegate.is_null() || expected.is_null() || object_getClass(delegate) != expected {
            return Err(io::Error::other("Unexpected AppKit application delegate"));
        }
        let selector = sel_registerName(c"applicationShouldTerminate:".as_ptr());
        if !class_getInstanceMethod(expected, selector).is_null()
            || (class_addMethod(expected, selector, should_terminate, c"Q@:@".as_ptr()) as i8) == 0
        {
            return Err(io::Error::other(
                "Could not register the AppKit Quit delegate method",
            ));
        }
    }
    REQUEST_QUIT.with(|request| {
        request
            .set(Box::new(request_quit))
            .map_err(|_| io::Error::other("AppKit Quit already installed"))
    })
}

extern "C" fn should_terminate(_: Object, _: Selector, _: Object) -> usize {
    // AppKit asks on the main thread. A failure must still cancel this native
    // termination so the process cannot exit before Runtime confirms cleanup.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        REQUEST_QUIT.with(|request| {
            if let Some(request) = request.get() {
                request();
            }
        });
    }));
    // NSTerminateCancel. Tauri performs the eventual confirmed exit.
    0
}
