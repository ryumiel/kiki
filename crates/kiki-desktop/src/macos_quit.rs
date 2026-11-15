//! Bridge AppKit termination and application visibility into desktop owners.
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
type ObserveNotification = unsafe extern "C" fn(Object, Selector, Object, Selector, Object, Object);

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    static NSApplicationDidHideNotification: Object;
    static NSApplicationDidUnhideNotification: Object;
}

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
        implementation: *const c_void,
        types: *const c_char,
    ) -> ObjcBool;
}

unsafe extern "C" {
    fn pthread_main_np() -> std::ffi::c_int;
}

thread_local! {
    static REQUEST_QUIT: OnceCell<Box<dyn Fn()>> = OnceCell::new();
    static APPLICATION_VISIBILITY: OnceCell<Box<dyn Fn(bool)>> = OnceCell::new();
}

pub(crate) fn install(
    request_quit: impl Fn() + 'static,
    application_visibility: impl Fn(bool) + 'static,
) -> io::Result<()> {
    // SAFETY: pthread_main_np takes no arguments and can run on any thread.
    if unsafe { pthread_main_np() } != 1 {
        return Err(io::Error::other(
            "AppKit application observers require the main thread",
        ));
    }

    // SAFETY: Tauri setup runs after Tao installs the NSApplication delegate.
    // Lookup messages return Objective-C objects. We use the AppKit SDK ABIs
    // for the termination method, notifications, and observer registration.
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
            || (class_addMethod(
                expected,
                selector,
                should_terminate as *const c_void,
                c"Q@:@".as_ptr(),
            ) as i8)
                == 0
        {
            return Err(io::Error::other(
                "Could not register the AppKit Quit delegate method",
            ));
        }
        // Register explicitly with NSNotificationCenter because Tao installed
        // its delegate before these extra selectors existed.
        let center_class = objc_getClass(c"NSNotificationCenter".as_ptr());
        let center = objc_msgSend(center_class, sel_registerName(c"defaultCenter".as_ptr()));
        if center.is_null() {
            return Err(io::Error::other(
                "AppKit notification center is unavailable",
            ));
        }
        let observe = std::mem::transmute::<*const c_void, ObserveNotification>(
            objc_msgSend as *const c_void,
        );
        for (selector, implementation, notification) in [
            (
                c"kikiApplicationDidHide:",
                application_did_hide as *const c_void,
                NSApplicationDidHideNotification,
            ),
            (
                c"kikiApplicationDidUnhide:",
                application_did_unhide as *const c_void,
                NSApplicationDidUnhideNotification,
            ),
        ] {
            let selector = sel_registerName(selector.as_ptr());
            if notification.is_null()
                || !class_getInstanceMethod(expected, selector).is_null()
                || (class_addMethod(expected, selector, implementation, c"v@:@".as_ptr()) as i8)
                    == 0
            {
                return Err(io::Error::other(
                    "Could not register AppKit visibility observer",
                ));
            }
            // The selector has NSNotificationCenter's void callback ABI.
            // Observe only the shared application for the Tao delegate's lifetime.
            observe(
                center,
                sel_registerName(c"addObserver:selector:name:object:".as_ptr()),
                delegate,
                selector,
                notification,
                app,
            );
        }
    }
    REQUEST_QUIT.with(|request| {
        request
            .set(Box::new(request_quit))
            .map_err(|_| io::Error::other("AppKit Quit already installed"))
    })?;
    APPLICATION_VISIBILITY.with(|observer| {
        observer
            .set(Box::new(application_visibility))
            .map_err(|_| io::Error::other("AppKit visibility observer already installed"))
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

fn application_visibility_changed(visible: bool) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        APPLICATION_VISIBILITY.with(|observer| {
            if let Some(observer) = observer.get() {
                observer(visible);
            }
        });
    }));
}

extern "C" fn application_did_hide(_: Object, _: Selector, _: Object) {
    application_visibility_changed(false);
}

extern "C" fn application_did_unhide(_: Object, _: Selector, _: Object) {
    application_visibility_changed(true);
}
