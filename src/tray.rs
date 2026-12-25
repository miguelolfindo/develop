//! Develop's icon by the clock (Windows) or in the menu bar (Mac), while something of Develop runs
//! without its window (see background.rs, which decides everything; this only shows it). Each
//! system's own calls, as nothing else in Develop needs them.

/// What a click asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Open,
    Page,
    TurnOff,
    Quit,
}

/// The icon's menu now.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Menu {
    /// One line on what is running.
    pub status: String,
    /// The server runs on this computer.
    pub server: bool,
}

impl Menu {
    /// The menu's lines: what each does (None: only text), and where a dividing line comes before.
    fn lines(&self) -> Vec<(Option<Choice>, String, bool)> {
        let mut v = vec![(None, self.status.clone(), false), (Some(Choice::Open), "Open Develop".to_owned(), true)];
        if self.server {
            v.push((Some(Choice::Page), "Server page".into(), false));
            v.push((Some(Choice::TurnOff), "Turn off the server on this computer".into(), true));
        }
        v.push((Some(Choice::Quit), "Quit until Develop is opened again".into(), !self.server));
        v
    }
}

/// What happened: about a second went by, or something was chosen.
pub enum Event {
    Tick,
    Chosen(Choice),
}

/// What to do about it.
#[derive(Default)]
pub struct Reply {
    pub menu: Menu,
    /// Say this once, beside the icon.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub say: Option<String>,
    /// Take the icon away and end.
    pub end: bool,
}

type Decide = Box<dyn FnMut(Event) -> Reply>;

#[cfg(any(windows, target_os = "macos"))]
thread_local! {
    static DECIDE: std::cell::RefCell<Option<Decide>> = const { std::cell::RefCell::new(None) };
}

#[cfg(any(windows, target_os = "macos"))]
fn decide(e: Event) -> Option<Reply> {
    // (Not while deciding already: a menu that is open lets the clock tick on.)
    DECIDE.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.as_mut().map(|f| f(e))))
}

/// Show the icon until `decide` says to end. Call it on the program's first thread.
pub fn run(decide: Decide) {
    #[cfg(windows)]
    windows_icon::run(decide);
    #[cfg(target_os = "macos")]
    mac_icon::run(decide);
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // No icon here: only the work.
        let mut decide = decide;
        while !decide(Event::Tick).end {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

#[cfg(windows)]
mod windows_icon {
    use super::{Choice, Event, Menu, Reply};
    use std::cell::RefCell;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// The icon's own message, with what the mouse did in it.
    const ICON: u32 = WM_APP + 1;
    const CLOCK: usize = 1;

    struct Shown {
        /// The icon is there (it can't be before the taskbar is, as when the computer starts).
        added: bool,
        menu: Menu,
        /// Sent when the taskbar was started again: it has forgotten the icon.
        taskbar_new: u32,
    }
    thread_local! {
        static SHOWN: RefCell<Shown> = RefCell::new(Shown { added: false, menu: Menu::default(), taskbar_new: 0 });
    }

    pub fn run(decide: super::Decide) {
        super::DECIDE.with(|d| *d.borrow_mut() = Some(decide));
        // SAFETY: the usual calls for a window that is never shown, all on this thread.
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else { return };
            let class = WNDCLASSW { lpfnWndProc: Some(message), hInstance: module.into(), lpszClassName: w!("DevelopBackground"), ..Default::default() };
            RegisterClassW(&class);
            let taskbar_new = RegisterWindowMessageW(w!("TaskbarCreated"));
            SHOWN.with(|s| s.borrow_mut().taskbar_new = taskbar_new);
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("DevelopBackground"), w!("Develop in the background"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, module, None);
            if window.0 == 0 {
                return;
            }
            SetTimer(window, CLOCK, 1000, None);
            happened(window, Event::Tick);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn data(window: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, ..Default::default() }
    }

    /// Text into one of the icon's fixed places, cut to fit.
    fn put(place: &mut [u16], text: &str) {
        let room = place.len() - 1;
        let mut n = 0;
        for c in text.chars() {
            let mut two = [0u16; 2];
            let units = c.encode_utf16(&mut two);
            if n + units.len() > room {
                break;
            }
            place[n..n + units.len()].copy_from_slice(units);
            n += units.len();
        }
        place[n] = 0;
    }

    fn happened(window: HWND, e: Event) {
        let Some(Reply { menu, say, end }) = super::decide(e) else { return };
        // SAFETY: the icon belongs to this window, and its data outlives each call.
        unsafe {
            if end {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data(window));
                let _ = DestroyWindow(window);
                return;
            }
            SHOWN.with(|s| {
                let mut s = s.borrow_mut();
                if !s.added || s.menu != menu {
                    let mut d = data(window);
                    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                    d.uCallbackMessage = ICON;
                    // (The program's own icon, resource 1; see assets/app.rc.)
                    let module = GetModuleHandleW(None).unwrap_or_default();
                    let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
                    d.hIcon = LoadImageW(module, PCWSTR(1 as *const u16), IMAGE_ICON, cx, cy, LR_SHARED).map(|h| HICON(h.0)).unwrap_or_default();
                    put(&mut d.szTip, &format!("Develop: {}", menu.status));
                    s.added = Shell_NotifyIconW(if s.added { NIM_MODIFY } else { NIM_ADD }, &d).as_bool();
                    s.menu = menu;
                }
            });
            if let Some(text) = say {
                let mut d = data(window);
                d.uFlags = NIF_INFO;
                d.dwInfoFlags = NIIF_NONE;
                put(&mut d.szInfoTitle, "Develop");
                put(&mut d.szInfo, &text);
                let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
            }
        }
    }

    /// The menu at the pointer; what was chosen.
    unsafe fn ask(window: HWND) -> Option<Choice> {
        let lines = SHOWN.with(|s| s.borrow().menu.lines());
        let menu = CreatePopupMenu().ok()?;
        for (i, (choice, text, line)) in lines.iter().enumerate() {
            if *line {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            // ("&" would underline the next letter.)
            let _ = AppendMenuW(menu, if choice.is_some() { MF_STRING } else { MF_STRING | MF_GRAYED }, i + 1, &HSTRING::from(text.replace('&', "&&")));
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // In front first, or the menu stays when something else is clicked.
        let _ = SetForegroundWindow(window);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, window, None).0;
        let _ = DestroyMenu(menu);
        lines.get((picked as usize).checked_sub(1)?).and_then(|l| l.0)
    }

    unsafe extern "system" fn message(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            WM_TIMER if w.0 == CLOCK => happened(window, Event::Tick),
            ICON => match l.0 as u32 {
                WM_LBUTTONUP => happened(window, Event::Chosen(Choice::Open)),
                WM_RBUTTONUP => {
                    if let Some(c) = ask(window) {
                        happened(window, Event::Chosen(c));
                    }
                }
                _ => {}
            },
            WM_DESTROY => PostQuitMessage(0),
            WM_CLOSE => happened(window, Event::Chosen(Choice::Quit)),
            m if m != 0 && m == SHOWN.with(|s| s.borrow().taskbar_new) => {
                SHOWN.with(|s| s.borrow_mut().added = false);
                happened(window, Event::Tick);
            }
            _ => return DefWindowProcW(window, msg, w, l),
        }
        LRESULT(0)
    }
}

#[cfg(target_os = "macos")]
mod mac_icon {
    use super::{Choice, Event, Menu, Reply};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
    use objc2_foundation::{NSData, NSSize, NSString, NSTimer};
    use std::cell::RefCell;

    struct Shown {
        item: Retained<NSStatusItem>,
        menu: Option<Menu>,
    }
    thread_local! {
        static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    }

    define_class!(
        // SAFETY: a plain object used on the first thread only.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "DevelopBackground"]
        struct Background;

        unsafe impl NSObjectProtocol for Background {}

        unsafe impl NSApplicationDelegate for Background {
            /// Develop was opened again (from the Dock or Finder) while only this runs: macOS asks
            /// the copy that is running, which has no window, so it opens one.
            #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
            fn reopen(&self, _app: &NSApplication, _windows: bool) -> bool {
                happened(self, Event::Chosen(Choice::Open));
                false
            }
        }

        impl Background {
            #[unsafe(method(tick:))]
            fn tick(&self, _timer: &NSTimer) {
                happened(self, Event::Tick);
            }

            #[unsafe(method(chosen:))]
            fn chosen(&self, item: &NSMenuItem) {
                let lines = SHOWN.with(|s| s.borrow().as_ref().and_then(|s| s.menu.as_ref().map(Menu::lines)));
                if let Some(c) = lines.and_then(|l| l.get(item.tag() as usize).and_then(|l| l.0)) {
                    happened(self, Event::Chosen(c));
                }
            }
        }
    );

    pub fn run(decide: super::Decide) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        super::DECIDE.with(|d| *d.borrow_mut() = Some(decide));
        let app = NSApplication::sharedApplication(mtm);
        // In the menu bar only: not in the Dock.
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        // SAFETY: `init` of a plain object.
        let me: Retained<Background> = unsafe { msg_send![Background::alloc(mtm), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*me)));
        // (-2: as wide as it is high.)
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-2.0);
        if let Some(button) = item.button(mtm) {
            let data = NSData::with_bytes(include_bytes!("../assets/icon-256.png"));
            if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
                image.setSize(NSSize::new(18.0, 18.0));
                button.setImage(Some(&image));
            }
        }
        SHOWN.with(|s| *s.borrow_mut() = Some(Shown { item, menu: None }));
        happened(&me, Event::Tick);
        // SAFETY: `tick:` takes the timer, and the object lives as long as the program.
        let _timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(1.0, &me, sel!(tick:), None, true) };
        app.run();
    }

    fn happened(me: &Background, e: Event) {
        let Some(Reply { menu, say: _, end }) = super::decide(e) else { return };
        if end {
            // The end of the program takes the icon away.
            std::process::exit(0);
        }
        let mtm = me.mtm();
        SHOWN.with(|s| {
            let mut s = s.borrow_mut();
            let Some(s) = s.as_mut() else { return };
            if s.menu.as_ref() == Some(&menu) {
                return;
            }
            let list = NSMenu::new(mtm);
            list.setAutoenablesItems(false);
            for (i, (choice, text, line)) in menu.lines().iter().enumerate() {
                if *line {
                    list.addItem(&NSMenuItem::separatorItem(mtm));
                }
                // SAFETY: `chosen:` takes the menu item.
                let entry = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(text), Some(sel!(chosen:)), &NSString::from_str("")) };
                // SAFETY: the object lives as long as the program.
                unsafe { entry.setTarget(Some(me as &AnyObject)) };
                entry.setTag(i as isize);
                entry.setEnabled(choice.is_some());
                list.addItem(&entry);
            }
            s.item.setMenu(Some(&list));
            s.menu = Some(menu);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_offers_what_applies() {
        let choices = |server: bool| Menu { status: "x".into(), server }.lines().into_iter().filter_map(|l| l.0).collect::<Vec<_>>();
        assert_eq!(choices(true), [Choice::Open, Choice::Page, Choice::TurnOff, Choice::Quit]);
        assert_eq!(choices(false), [Choice::Open, Choice::Quit]);
    }
}
