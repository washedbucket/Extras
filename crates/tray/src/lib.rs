//! `tray`: the Linux tray: a StatusNotifierItem on the session bus, with its menu served as `com.canonical.dbusmenu`, the
//! way KDE, GNOME (with the AppIndicator extension), XFCE, Cinnamon and the other desktops show tray icons.
//! `libdbus-1.so.3` is opened at run time, so nothing is needed to build, and a desktop without a
//! StatusNotifierWatcher gets a clear error instead of an icon.
//!
//! Left clicks (`Activate`) become `Event::Click`; a menu entry chosen in the desktop's own menu becomes
//! `Event::Menu(id)`. Nested menus, separators, disabled entries and check marks are carried over.
//! shortcut: the item registers once; if the desktop's watcher restarts the icon is gone until the next `set`.

#![cfg(unix)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

/// One entry of the menu: a command, a separator, a check or a submenu.
#[derive(Debug, Clone, Default)]
pub struct MenuItem {
    pub id: String,
    pub text: String,
    pub enabled: Option<bool>,
    pub checked: Option<bool>,
    pub separator: bool,
    pub items: Vec<MenuItem>,
}

impl MenuItem {
    pub fn new(id: &str, text: &str) -> MenuItem {
        MenuItem { id: id.into(), text: text.into(), ..Default::default() }
    }

    pub fn submenu(text: &str, items: Vec<MenuItem>) -> MenuItem {
        MenuItem { text: text.into(), items, ..Default::default() }
    }
}

/// What the notification area shows: a title, the tooltip and the menu.
#[derive(Debug, Clone, Default)]
pub struct Tray {
    pub title: String,
    pub tooltip: String,
    pub menu: Vec<MenuItem>,
}

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

type Conn = c_void;
type Msg = c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct Iter([u64; 16]);

#[repr(C)]
struct VTable {
    unregister: Option<unsafe extern "C" fn(*mut Conn, *mut c_void)>,
    message: unsafe extern "C" fn(*mut Conn, *mut Msg, *mut c_void) -> c_int,
    pad: [Option<unsafe extern "C" fn()>; 4],
}

macro_rules! dbus {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Dbus { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl Dbus {
            fn load() -> Option<Dbus> {
                let library = ["libdbus-1.so.3", "libdbus-1.so", "/usr/pkg/lib/libdbus-1.so"]
                    .iter()
                    .map(|n| {
                        let n = CString::new(*n).expect("no nul");
                        unsafe { dlopen(n.as_ptr(), 2) }
                    })
                    .find(|h| !h.is_null())?;
                Some(Dbus { $($name: unsafe {
                    let symbol = dlsym(library, concat!(stringify!($name), "\0").as_ptr() as *const c_char);
                    if symbol.is_null() { return None; }
                    std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(symbol)
                },)* })
            }
        }
    };
}

dbus! {
    dbus_threads_init_default: fn() -> u32;
    dbus_error_init: fn(*mut c_void);
    dbus_bus_get_private: fn(c_int, *mut c_void) -> *mut Conn;
    dbus_bus_request_name: fn(*mut Conn, *const c_char, u32, *mut c_void) -> c_int;
    dbus_connection_register_object_path: fn(*mut Conn, *const c_char, *const VTable, *mut c_void) -> u32;
    dbus_connection_read_write: fn(*mut Conn, c_int) -> u32;
    dbus_connection_dispatch: fn(*mut Conn) -> c_int;
    dbus_connection_send: fn(*mut Conn, *mut Msg, *mut u32) -> u32;
    dbus_connection_send_with_reply_and_block: fn(*mut Conn, *mut Msg, c_int, *mut c_void) -> *mut Msg;
    dbus_connection_flush: fn(*mut Conn);
    dbus_connection_close: fn(*mut Conn);
    dbus_connection_set_exit_on_disconnect: fn(*mut Conn, u32);
    dbus_connection_unref: fn(*mut Conn);
    dbus_message_new_method_call: fn(*const c_char, *const c_char, *const c_char, *const c_char) -> *mut Msg;
    dbus_message_new_method_return: fn(*mut Msg) -> *mut Msg;
    dbus_message_unref: fn(*mut Msg);
    dbus_message_get_path: fn(*mut Msg) -> *const c_char;
    dbus_message_get_interface: fn(*mut Msg) -> *const c_char;
    dbus_message_get_member: fn(*mut Msg) -> *const c_char;
    dbus_message_iter_init: fn(*mut Msg, *mut Iter) -> u32;
    dbus_message_iter_init_append: fn(*mut Msg, *mut Iter);
    dbus_message_iter_get_arg_type: fn(*mut Iter) -> c_int;
    dbus_message_iter_get_basic: fn(*mut Iter, *mut c_void);
    dbus_message_iter_next: fn(*mut Iter) -> u32;
    dbus_message_iter_recurse: fn(*mut Iter, *mut Iter);
    dbus_message_iter_append_basic: fn(*mut Iter, c_int, *const c_void) -> u32;
    dbus_message_iter_open_container: fn(*mut Iter, c_int, *const c_char, *mut Iter) -> u32;
    dbus_message_iter_close_container: fn(*mut Iter, *mut Iter) -> u32;
}

const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const SNI: &str = "org.kde.StatusNotifierItem";
const DBUSMENU: &str = "com.canonical.dbusmenu";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// What the desktop reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Click,
    Menu(String),
}

struct Writer<'a> {
    d: &'a Dbus,
    it: Iter,
}

impl<'a> Writer<'a> {
    fn new(d: &'a Dbus, msg: *mut Msg) -> Writer<'a> {
        let mut it = Iter([0; 16]);
        unsafe { (d.dbus_message_iter_init_append)(msg, &mut it) };
        Writer { d, it }
    }

    fn basic<T>(&mut self, kind: u8, v: &T) -> &mut Self {
        unsafe { (self.d.dbus_message_iter_append_basic)(&mut self.it, kind as c_int, v as *const T as *const c_void) };
        self
    }

    fn text(&mut self, kind: u8, s: &str) -> &mut Self {
        let c = CString::new(s.replace('\0', "")).expect("no nul");
        let p = c.as_ptr();
        self.basic(kind, &p)
    }

    fn s(&mut self, s: &str) -> &mut Self {
        self.text(b's', s)
    }

    fn o(&mut self, s: &str) -> &mut Self {
        self.text(b'o', s)
    }

    fn i(&mut self, v: i32) -> &mut Self {
        self.basic(b'i', &v)
    }

    fn u(&mut self, v: u32) -> &mut Self {
        self.basic(b'u', &v)
    }

    fn b(&mut self, v: bool) -> &mut Self {
        self.basic(b'b', &(v as u32))
    }

    fn open(&mut self, kind: u8, signature: Option<&str>, f: impl FnOnce(&mut Writer)) -> &mut Self {
        let sig = signature.map(|s| CString::new(s).expect("no nul"));
        let mut sub = Writer { d: self.d, it: Iter([0; 16]) };
        unsafe {
            (self.d.dbus_message_iter_open_container)(
                &mut self.it,
                kind as c_int,
                sig.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                &mut sub.it,
            );
            f(&mut sub);
            (self.d.dbus_message_iter_close_container)(&mut self.it, &mut sub.it);
        }
        self
    }

    /// A variant holding what `f` writes, of D-Bus type `signature`.
    fn variant(&mut self, signature: &str, f: impl FnOnce(&mut Writer)) -> &mut Self {
        self.open(b'v', Some(signature), f)
    }

    /// One `{sv}` entry.
    fn entry(&mut self, key: &str, signature: &str, f: impl FnOnce(&mut Writer)) -> &mut Self {
        self.open(b'e', None, |w| {
            w.s(key);
            w.variant(signature, f);
        })
    }

    /// An `a(iiay)` icon list holding one picture.
    fn pixmaps(&mut self, picture: &Option<(i32, i32, Vec<u8>)>) -> &mut Self {
        self.open(b'a', Some("(iiay)"), |w| {
            if let Some((width, height, argb)) = picture {
                w.open(b'r', None, |w| {
                    w.i(*width).i(*height);
                    w.open(b'a', Some("y"), |w| {
                        for byte in argb {
                            w.basic(b'y', byte);
                        }
                    });
                });
            }
        })
    }
}

struct Reader<'a> {
    d: &'a Dbus,
    it: Iter,
    ok: bool,
}

impl<'a> Reader<'a> {
    fn new(d: &'a Dbus, msg: *mut Msg) -> Reader<'a> {
        let mut it = Iter([0; 16]);
        let ok = unsafe { (d.dbus_message_iter_init)(msg, &mut it) } != 0;
        Reader { d, it, ok }
    }

    fn kind(&mut self) -> u8 {
        if self.ok { unsafe { (self.d.dbus_message_iter_get_arg_type)(&mut self.it) as u8 } } else { 0 }
    }

    fn advance(&mut self) {
        self.ok = self.ok && unsafe { (self.d.dbus_message_iter_next)(&mut self.it) } != 0;
    }

    fn string(&mut self) -> Option<String> {
        if !matches!(self.kind(), b's' | b'o') {
            return None;
        }
        let mut p: *const c_char = std::ptr::null();
        unsafe { (self.d.dbus_message_iter_get_basic)(&mut self.it, &mut p as *mut _ as *mut c_void) };
        self.advance();
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    fn int(&mut self) -> Option<i32> {
        if !matches!(self.kind(), b'i' | b'u') {
            return None;
        }
        let mut v = 0u32;
        unsafe { (self.d.dbus_message_iter_get_basic)(&mut self.it, &mut v as *mut _ as *mut c_void) };
        self.advance();
        Some(v as i32)
    }

    /// The contents of the array or struct at the cursor.
    fn inside(&mut self) -> Option<Reader<'a>> {
        if !matches!(self.kind(), b'a' | b'r') {
            return None;
        }
        let mut sub = Reader { d: self.d, it: Iter([0; 16]), ok: true };
        unsafe { (self.d.dbus_message_iter_recurse)(&mut self.it, &mut sub.it) };
        sub.ok = sub.kind() != 0;
        self.advance();
        Some(sub)
    }
}

/// One entry of the menu as the desktop sees it; id 0 is the root.
struct Entry {
    id: i32,
    name: String,
    text: String,
    enabled: bool,
    checked: Option<bool>,
    separator: bool,
    children: Vec<usize>,
}

fn flatten(items: &[MenuItem], out: &mut Vec<Entry>) -> Vec<usize> {
    let mut mine = Vec::new();
    for item in items {
        let at = out.len();
        out.push(Entry {
            id: at as i32,
            name: item.id.clone(),
            text: item.text.clone(),
            enabled: item.enabled.unwrap_or(true),
            checked: item.checked,
            separator: item.separator,
            children: Vec::new(),
        });
        let children = flatten(&item.items, out);
        out[at].children = children;
        mine.push(at);
    }
    mine
}

struct State {
    d: Dbus,
    conn: *mut Conn,
    title: String,
    tooltip: String,
    icon: Option<(i32, i32, Vec<u8>)>,
    entries: Vec<Entry>,
    on: Box<dyn Fn(Event) + Send>,
}

/// RGBA to the ARGB bytes the item interface wants.
fn argb(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect()
}

impl State {
    fn menu_props(&self, w: &mut Writer, entry: &Entry) {
        if entry.id == 0 {
            w.entry("children-display", "s", |w| {
                w.s("submenu");
            });
            return;
        }
        if entry.separator {
            w.entry("type", "s", |w| {
                w.s("separator");
            });
            return;
        }
        w.entry("label", "s", |w| {
            w.s(&entry.text.replace('_', "__"));
        });
        if !entry.enabled {
            w.entry("enabled", "b", |w| {
                w.b(false);
            });
        }
        if let Some(on) = entry.checked {
            w.entry("toggle-type", "s", |w| {
                w.s("checkmark");
            });
            w.entry("toggle-state", "i", |w| {
                w.i(on as i32);
            });
        }
        if !entry.children.is_empty() {
            w.entry("children-display", "s", |w| {
                w.s("submenu");
            });
        }
    }

    fn layout(&self, w: &mut Writer, at: usize, depth: i32) {
        let entry = &self.entries[at];
        w.open(b'r', None, |w| {
            w.i(entry.id);
            w.open(b'a', Some("{sv}"), |w| self.menu_props(w, entry));
            w.open(b'a', Some("v"), |w| {
                if depth != 0 {
                    for child in &entry.children {
                        w.variant("(ia{sv}av)", |w| self.layout(w, *child, depth - 1));
                    }
                }
            });
        });
    }

    fn item_property(&self, w: &mut Writer, name: &str) -> bool {
        match name {
            "Category" => w.variant("s", |w| {
                w.s("ApplicationStatus");
            }),
            "Id" => w.variant("s", |w| {
                w.s(&self.title);
            }),
            "Title" => w.variant("s", |w| {
                w.s(&self.title);
            }),
            "Status" => w.variant("s", |w| {
                w.s("Active");
            }),
            "WindowId" => w.variant("u", |w| {
                w.u(0);
            }),
            "IconName" => w.variant("s", |w| {
                w.s(if self.icon.is_some() { "" } else { "application-x-executable" });
            }),
            "IconPixmap" => w.variant("a(iiay)", |w| {
                w.pixmaps(&self.icon);
            }),
            "OverlayIconName" | "AttentionIconName" | "AttentionMovieName" => w.variant("s", |w| {
                w.s("");
            }),
            "OverlayIconPixmap" | "AttentionIconPixmap" => w.variant("a(iiay)", |w| {
                w.pixmaps(&None);
            }),
            "ToolTip" => w.variant("(sa(iiay)ss)", |w| {
                w.open(b'r', None, |w| {
                    w.s("").pixmaps(&None).s(&self.tooltip).s("");
                });
            }),
            "ItemIsMenu" => w.variant("b", |w| {
                w.b(false);
            }),
            "Menu" => w.variant("o", |w| {
                w.o(MENU);
            }),
            _ => return false,
        };
        true
    }

    fn menu_property(&self, w: &mut Writer, name: &str) -> bool {
        match name {
            "Version" => w.variant("u", |w| {
                w.u(3);
            }),
            "TextDirection" => w.variant("s", |w| {
                w.s("ltr");
            }),
            "Status" => w.variant("s", |w| {
                w.s("normal");
            }),
            "IconThemePath" => w.variant("as", |w| {
                w.open(b'a', Some("s"), |_| {});
            }),
            _ => return false,
        };
        true
    }

    fn properties(&self, interface: &str) -> &'static [&'static str] {
        match interface {
            SNI => &[
                "Category",
                "Id",
                "Title",
                "Status",
                "WindowId",
                "IconName",
                "IconPixmap",
                "OverlayIconName",
                "OverlayIconPixmap",
                "AttentionIconName",
                "AttentionIconPixmap",
                "AttentionMovieName",
                "ToolTip",
                "ItemIsMenu",
                "Menu",
            ],
            DBUSMENU => &["Version", "TextDirection", "Status", "IconThemePath"],
            _ => &[],
        }
    }

    fn property(&self, interface: &str, w: &mut Writer, name: &str) -> bool {
        match interface {
            SNI => self.item_property(w, name),
            DBUSMENU => self.menu_property(w, name),
            _ => false,
        }
    }

    fn clicked(&self, id: i32) {
        if let Some(entry) = usize::try_from(id).ok().and_then(|i| self.entries.get(i))
            && entry.id != 0
            && !entry.separator
            && entry.enabled
            && entry.children.is_empty()
        {
            (self.on)(Event::Menu(entry.name.clone()));
        }
    }

    /// Answers one call; false when it is none of ours.
    fn reply(&self, path: &str, interface: &str, member: &str, args: &mut Reader, w: &mut Writer) -> bool {
        match (interface, member) {
            (PROPERTIES, "Get") => {
                let (Some(iface), Some(name)) = (args.string(), args.string()) else { return false };
                self.property(&iface, w, &name)
            }
            (PROPERTIES, "GetAll") => {
                let Some(iface) = args.string() else { return false };
                w.open(b'a', Some("{sv}"), |w| {
                    for name in self.properties(&iface) {
                        w.open(b'e', None, |w| {
                            w.s(name);
                            self.property(&iface, w, name);
                        });
                    }
                });
                true
            }
            (SNI, "Activate" | "SecondaryActivate") => {
                (self.on)(Event::Click);
                true
            }
            (SNI, "ContextMenu" | "Scroll") => true,
            (DBUSMENU, "GetLayout") => {
                let parent = args.int().unwrap_or(0);
                let depth = args.int().unwrap_or(-1);
                let at = usize::try_from(parent).ok().filter(|i| *i < self.entries.len()).unwrap_or(0);
                w.u(1);
                self.layout(w, at, depth);
                true
            }
            (DBUSMENU, "GetGroupProperties") => {
                let mut ids = Vec::new();
                if let Some(mut list) = args.inside() {
                    while let Some(id) = list.int() {
                        ids.push(id);
                    }
                }
                if ids.is_empty() {
                    ids = self.entries.iter().map(|e| e.id).collect();
                }
                w.open(b'a', Some("(ia{sv})"), |w| {
                    for id in ids {
                        let Some(entry) = usize::try_from(id).ok().and_then(|i| self.entries.get(i)) else { continue };
                        w.open(b'r', None, |w| {
                            w.i(entry.id);
                            w.open(b'a', Some("{sv}"), |w| self.menu_props(w, entry));
                        });
                    }
                });
                true
            }
            (DBUSMENU, "GetProperty") => {
                let id = args.int().unwrap_or(-1);
                let name = args.string().unwrap_or_default();
                let Some(entry) = usize::try_from(id).ok().and_then(|i| self.entries.get(i)) else { return false };
                match name.as_str() {
                    "label" => {
                        w.variant("s", |w| {
                            w.s(&entry.text);
                        });
                        true
                    }
                    _ => false,
                }
            }
            (DBUSMENU, "Event") => {
                let id = args.int().unwrap_or(-1);
                if args.string().as_deref() == Some("clicked") {
                    self.clicked(id);
                }
                true
            }
            (DBUSMENU, "EventGroup") => {
                if let Some(mut list) = args.inside() {
                    while let Some(mut event) = list.inside() {
                        let id = event.int().unwrap_or(-1);
                        if event.string().as_deref() == Some("clicked") {
                            self.clicked(id);
                        }
                    }
                }
                w.open(b'a', Some("i"), |_| {});
                true
            }
            (DBUSMENU, "AboutToShow") => {
                w.b(false);
                true
            }
            _ => {
                let _ = path;
                false
            }
        }
    }
}

unsafe extern "C" fn handle(_conn: *mut Conn, msg: *mut Msg, data: *mut c_void) -> c_int {
    unsafe {
        let state = &*(data as *const State);
        let get = |p: *const c_char| {
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        let d: &Dbus = &*(&state.d as *const Dbus);
        let (path, interface, member) = (
            get((d.dbus_message_get_path)(msg)),
            get((d.dbus_message_get_interface)(msg)),
            get((d.dbus_message_get_member)(msg)),
        );
        let reply = (d.dbus_message_new_method_return)(msg);
        let mut args = Reader::new(d, msg);
        let mut w = Writer::new(d, reply);
        let handled = state.reply(&path, &interface, &member, &mut args, &mut w);
        if handled {
            (d.dbus_connection_send)(state.conn, reply, std::ptr::null_mut());
        }
        (d.dbus_message_unref)(reply);
        if handled { 0 } else { 1 }
    }
}

struct Carried<T>(T);
unsafe impl<T> Send for Carried<T> {}

/// A tray icon on the bus; dropping it takes the icon away.
pub struct Item {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Item {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The name the item takes on the bus, made unique by the process and by `serial`.
fn bus_name(serial: u32) -> String {
    format!("org.kde.StatusNotifierItem-{}-{serial}", std::process::id())
}

/// Puts `tray` in the notification area. `image` is the icon as (width, height, RGBA).
pub fn start(tray: &Tray, image: Option<(u32, u32, Vec<u8>)>, on: Box<dyn Fn(Event) + Send>) -> Result<Item, String> {
    start_on(tray, image, on, None)
}

/// Like `start`, with the session bus address to use (the environment's when `None`), which tests give.
pub fn start_on(
    tray: &Tray,
    image: Option<(u32, u32, Vec<u8>)>,
    on: Box<dyn Fn(Event) + Send>,
    address: Option<&str>,
) -> Result<Item, String> {
    static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let d = Dbus::load().ok_or("the tray on Linux needs libdbus-1")?;
    if let Some(address) = address {
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", address) };
    }
    let mut entries = vec![Entry {
        id: 0,
        name: String::new(),
        text: String::new(),
        enabled: true,
        checked: None,
        separator: false,
        children: Vec::new(),
    }];
    let top = flatten(&tray.menu, &mut entries);
    entries[0].children = top;
    let icon = image.map(|(w, h, rgba)| (w as i32, h as i32, argb(&rgba)));
    let title = if tray.title.is_empty() { "app".to_string() } else { tray.title.clone() };
    let name = bus_name(SERIAL.fetch_add(1, Ordering::SeqCst));
    let conn = unsafe {
        (d.dbus_threads_init_default)();
        let mut error = [0usize; 8];
        (d.dbus_error_init)(error.as_mut_ptr() as *mut c_void);
        let conn = (d.dbus_bus_get_private)(0, error.as_mut_ptr() as *mut c_void);
        if conn.is_null() {
            return Err("the tray needs a D-Bus session bus".into());
        }
        (d.dbus_connection_set_exit_on_disconnect)(conn, 0);
        let cname = CString::new(name.as_str()).expect("no nul");
        let got = (d.dbus_bus_request_name)(conn, cname.as_ptr(), 4, error.as_mut_ptr() as *mut c_void);
        if got != 1 {
            (d.dbus_connection_close)(conn);
            (d.dbus_connection_unref)(conn);
            return Err("the tray could not take its name on the bus".into());
        }
        conn
    };
    let state = Box::new(State { d, conn, title, tooltip: tray.tooltip.clone(), icon, entries, on });
    static VTABLE: VTable = VTable { unregister: None, message: handle, pad: [None; 4] };
    let registered = unsafe {
        let data = &*state as *const State as *mut c_void;
        [ITEM, MENU].iter().all(|path| {
            let p = CString::new(*path).expect("no nul");
            (state.d.dbus_connection_register_object_path)(conn, p.as_ptr(), &VTABLE, data) != 0
        })
    };
    let finish = |state: &State| unsafe {
        (state.d.dbus_connection_close)(state.conn);
        (state.d.dbus_connection_unref)(state.conn);
    };
    if !registered {
        finish(&state);
        return Err("the tray could not publish its objects".into());
    }
    let watched = unsafe {
        let call = (state.d.dbus_message_new_method_call)(
            c"org.kde.StatusNotifierWatcher".as_ptr(),
            c"/StatusNotifierWatcher".as_ptr(),
            c"org.kde.StatusNotifierWatcher".as_ptr(),
            c"RegisterStatusNotifierItem".as_ptr(),
        );
        Writer::new(&state.d, call).s(&name);
        let mut error = [0usize; 8];
        (state.d.dbus_error_init)(error.as_mut_ptr() as *mut c_void);
        let reply =
            (state.d.dbus_connection_send_with_reply_and_block)(conn, call, 2000, error.as_mut_ptr() as *mut c_void);
        (state.d.dbus_message_unref)(call);
        let ok = !reply.is_null();
        if ok {
            (state.d.dbus_message_unref)(reply);
        }
        ok
    };
    if !watched {
        finish(&state);
        return Err("this desktop shows no tray icons (no StatusNotifierWatcher on the bus)".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let carried = Carried(state);
    let thread = std::thread::spawn(move || {
        let carried = carried;
        let state = carried.0;
        while !flag.load(Ordering::SeqCst) {
            unsafe {
                (state.d.dbus_connection_read_write)(state.conn, 100);
                while (state.d.dbus_connection_dispatch)(state.conn) == 0 {}
                (state.d.dbus_connection_flush)(state.conn);
            }
        }
        unsafe {
            (state.d.dbus_connection_close)(state.conn);
            (state.d.dbus_connection_unref)(state.conn);
        }
    });
    Ok(Item { stop, thread: Some(thread) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    unsafe extern "C" fn answer_empty(_conn: *mut Conn, msg: *mut Msg, data: *mut c_void) -> c_int {
        unsafe {
            let d = &*(data as *const Dbus);
            let reply = (d.dbus_message_new_method_return)(msg);
            let conn = *((data as *const u8).add(std::mem::size_of::<Dbus>()) as *const *mut Conn);
            (d.dbus_connection_send)(conn, reply, std::ptr::null_mut());
            (d.dbus_message_unref)(reply);
            0
        }
    }

    struct Watcher(Arc<AtomicBool>, Option<JoinHandle<()>>);

    impl Drop for Watcher {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            if let Some(t) = self.1.take() {
                let _ = t.join();
            }
        }
    }

    /// A stand-in for the desktop's StatusNotifierWatcher: owns its name and accepts every registration.
    fn watcher() -> Watcher {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (ready, wait) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            #[repr(C)]
            struct Holder {
                d: Dbus,
                conn: *mut Conn,
            }
            let d = Dbus::load().expect("libdbus");
            unsafe {
                let mut error = [0usize; 8];
                (d.dbus_error_init)(error.as_mut_ptr() as *mut c_void);
                let conn = (d.dbus_bus_get_private)(0, error.as_mut_ptr() as *mut c_void);
                assert!(!conn.is_null());
                (d.dbus_connection_set_exit_on_disconnect)(conn, 0);
                (d.dbus_bus_request_name)(
                    conn,
                    c"org.kde.StatusNotifierWatcher".as_ptr(),
                    4,
                    error.as_mut_ptr() as *mut c_void,
                );
                let holder = Box::new(Holder { d, conn });
                static VTABLE: VTable = VTable { unregister: None, message: answer_empty, pad: [None; 4] };
                (holder.d.dbus_connection_register_object_path)(
                    conn,
                    c"/StatusNotifierWatcher".as_ptr(),
                    &VTABLE,
                    &*holder as *const Holder as *mut c_void,
                );
                ready.send(()).unwrap();
                while !flag.load(Ordering::SeqCst) {
                    (holder.d.dbus_connection_read_write)(conn, 50);
                    while (holder.d.dbus_connection_dispatch)(conn) == 0 {}
                }
                (holder.d.dbus_connection_close)(conn);
                (holder.d.dbus_connection_unref)(conn);
            }
        });
        wait.recv_timeout(Duration::from_secs(5)).expect("the watcher starts");
        Watcher(stop, Some(thread))
    }

    fn call(address: &str, name: &str, path: &str, interface: &str, member: &str, args: &[&str]) -> String {
        let out = Command::new("busctl")
            .arg(format!("--address={address}"))
            .args(["call", name, path, interface, member])
            .args(args)
            .output()
            .expect("busctl runs");
        assert!(out.status.success(), "{member}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn the_icon_and_its_menu_are_served_and_clicks_arrive() {
        if Command::new("busctl").arg("--version").stdout(Stdio::null()).status().is_err() || Dbus::load().is_none() {
            return;
        }
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut daemon) = daemon else { return };
        let mut address = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(daemon.stdout.take().expect("piped")), &mut address)
            .unwrap();
        let address = address.trim().to_string();
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address) };
        let _watcher = watcher();
        let tray = Tray {
            tooltip: "tip".into(),
            title: "demo".into(),
            menu: vec![
                MenuItem::new("open", "Open"),
                MenuItem { separator: true, ..Default::default() },
                MenuItem { id: "mode".into(), text: "Mode".into(), checked: Some(true), ..Default::default() },
                MenuItem::submenu("More", vec![MenuItem::new("quit", "Quit")]),
            ],
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let item =
            start_on(&tray, Some((1, 1, vec![1, 2, 3, 4])), Box::new(move |e| tx.send(e).unwrap()), Some(&address))
                .expect("the item registers");
        let name = bus_name(1);
        let layout = call(&address, &name, "/MenuBar", DBUSMENU, "GetLayout", &["iias", "0", "5", "0"]);
        assert!(layout.contains("\"Open\"") && layout.contains("\"Quit\"") && layout.contains("separator"), "{layout}");
        let props = call(&address, &name, "/StatusNotifierItem", PROPERTIES, "GetAll", &["s", SNI]);
        assert!(
            props.contains("ApplicationStatus") && props.contains("\"tip\"") && props.contains("/MenuBar"),
            "{props}"
        );
        call(&address, &name, "/StatusNotifierItem", SNI, "Activate", &["ii", "0", "0"]);
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), Event::Click);
        call(&address, &name, "/MenuBar", DBUSMENU, "Event", &["isvu", "1", "clicked", "s", "", "0"]);
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), Event::Menu("open".into()));
        drop(item);
        let _ = daemon.kill();
    }
}
