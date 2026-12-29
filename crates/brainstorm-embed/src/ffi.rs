//! The vendored Casilda widget (see `vendor/casilda`), the only unsafe code here besides
//! the parent-death signal of the child process.

use gtk::glib;
use gtk::glib::translate::{FromGlibPtrNone, ToGlibPtr};
use std::ffi::{CString, c_char, c_uint, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

type WindowsFunc = unsafe extern "C" fn(c_uint, *mut c_void);

unsafe extern "C" {
    fn casilda_compositor_new(socket: *const c_char) -> *mut gtk::ffi::GtkWidget;
    fn casilda_compositor_is_listening(compositor: *mut gtk::ffi::GtkWidget)
    -> glib::ffi::gboolean;
    fn casilda_compositor_set_windows_func(
        compositor: *mut gtk::ffi::GtkWidget,
        func: Option<WindowsFunc>,
        user_data: *mut c_void,
    );
    fn casilda_compositor_close_windows(compositor: *mut gtk::ffi::GtkWidget);
}

type Callback = Box<dyn Fn(u32)>;

/// A compositor widget listening on a socket of its own.
pub struct Compositor {
    widget: gtk::Widget,
    /// What the C side calls; boxed twice for a thin pointer with a stable address.
    on_windows: Option<Box<Callback>>,
}

impl Compositor {
    /// None if the socket could not be created. GTK must be initialized on this thread.
    pub fn new(socket: &Path) -> Option<Self> {
        assert!(gtk::is_initialized_main_thread());
        let socket = CString::new(socket.as_os_str().as_bytes()).ok()?;
        // SAFETY: returns a new floating widget, which from_glib_none sinks.
        let widget =
            unsafe { gtk::Widget::from_glib_none(casilda_compositor_new(socket.as_ptr())) };
        let compositor = Self {
            widget,
            on_windows: None,
        };
        // SAFETY: the pointer is the live compositor held by `widget`.
        let listening = unsafe { casilda_compositor_is_listening(compositor.raw()) };
        (listening != 0).then_some(compositor)
    }

    pub fn widget(&self) -> &gtk::Widget {
        &self.widget
    }

    fn raw(&self) -> *mut gtk::ffi::GtkWidget {
        self.widget.to_glib_none().0
    }

    /// Called with the number of windows on screen, from inside the compositor: `f` must
    /// not destroy the view.
    pub fn connect_windows(&mut self, f: impl Fn(u32) + 'static) {
        unsafe extern "C" fn trampoline(n: c_uint, data: *mut c_void) {
            // SAFETY: `data` is the boxed closure, cleared in Drop before it is freed.
            let f = unsafe { &*(data as *const Callback) };
            f(n);
        }
        let mut f: Box<Callback> = Box::new(Box::new(f));
        let data = (&mut *f) as *mut Callback as *mut c_void;
        // SAFETY: live compositor; the closure outlives the registration.
        unsafe { casilda_compositor_set_windows_func(self.raw(), Some(trampoline), data) };
        self.on_windows = Some(f);
    }

    pub fn close_windows(&self) {
        // SAFETY: live compositor.
        unsafe { casilda_compositor_close_windows(self.raw()) };
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        // The widget may live on in a parent; it must not call into freed memory.
        // SAFETY: live compositor.
        unsafe { casilda_compositor_set_windows_func(self.raw(), None, std::ptr::null_mut()) };
    }
}
