use std::{
    ffi::OsStr,
    io,
    os::windows::ffi::OsStrExt,
    sync::mpsc::{Receiver, Sender, channel},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, TRUE, WPARAM},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, HBITMAP, ScreenToClient, SelectObject,
    },
    Storage::Xps::PrintWindow,
    System::{
        StationsAndDesktops::{
            CloseDesktop, CreateDesktopW, EnumDesktopWindows, HDESK, SetThreadDesktop,
        },
        Threading::{
            AttachThreadInput, CreateProcessW, GetCurrentThreadId, PROCESS_INFORMATION,
            STARTUPINFOW, TerminateProcess,
        },
    },
    UI::Input::KeyboardAndMouse::{
        GetKeyboardState, MAPVK_VK_TO_VSC, MapVirtualKeyW, SetKeyboardState, VkKeyScanW,
    },
    UI::WindowsAndMessaging::{
        CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT, ChildWindowFromPointEx, GUITHREADINFO,
        GetGUIThreadInfo, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId, IsIconic,
        IsWindow, IsWindowVisible, PW_RENDERFULLCONTENT, PostMessageW, SM_CXSCREEN, SM_CYSCREEN,
        SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONDOWN,
        WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    },
};

use krabb_process::{CREATE_SUSPENDED, TerminalJob};

use crate::{Button, Frame, Window};

/// The flags a button message carries for the button held down.
const MK_LBUTTON: u32 = 0x1;
const MK_RBUTTON: u32 = 0x2;

/// The mouse buttons, as the virtual keys the keyboard state also holds.
const LEFT_BUTTON: u16 = 0x01;
const RIGHT_BUTTON: u16 = 0x02;

/// The modifier keys a combination can hold, as virtual keys.
pub const SHIFT: u16 = 0x10;
pub const CONTROL: u16 = 0x11;
pub const ALT: u16 = 0x12;

/// The keys whose messages carry the extended-key flag, as the keyboard sends them.
const EXTENDED: [u16; 10] = [0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E];

/// How long the program may take to handle each message before Krabb asks again.
const PATIENCE_MS: u32 = 1000;

/// How long a key combination may take in all before Krabb lets the modifiers go.
const SETTLE: Duration = Duration::from_secs(10);

/// Every right on the desktop for the account that makes it, which no one else holds.
const DESKTOP_RIGHTS: u32 = 0x01FF | 0x000F_0000;

type Job = Box<dyn FnOnce() + Send>;

/// A hidden desktop and the thread that works on it, since a thread reaches the windows of the
/// desktop it is on.
pub struct Desktop {
    name: String,
    handle: usize,
    jobs: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
    /// Holds each program started here and everything it starts. Windows ends them all when this
    /// process goes away, in whatever way, because nobody could see or close them any more.
    programs: TerminalJob,
}

impl Desktop {
    /// Makes the hidden desktop NAME, which only this account may open.
    pub fn create(name: &str) -> io::Result<Self> {
        let wide = wide(OsStr::new(name));
        let programs = TerminalJob::new()?;

        // SAFETY: WIDE is terminated; the other arguments are optional and left null.
        let handle = unsafe {
            CreateDesktopW(
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                DESKTOP_RIGHTS,
                std::ptr::null(),
            )
        };

        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }

        let handle = handle as usize;
        let (jobs, received): (Sender<Job>, Receiver<Job>) = channel();
        let (ready, started) = channel::<io::Result<()>>();

        let worker =
            std::thread::Builder::new().name("hidden-desktop".into()).spawn(move || {
                // SAFETY: HANDLE is the desktop made above, and this new thread owns no windows yet.
                let moved = unsafe { SetThreadDesktop(handle as HDESK) } != 0;
                let _ = ready.send(if moved { Ok(()) } else { Err(io::Error::last_os_error()) });

                for job in received {
                    job();
                }
            })?;

        let desktop = Self {
            name: name.to_owned(),
            handle,
            jobs: Some(jobs),
            worker: Some(worker),
            programs,
        };

        started.recv().map_err(|_| io::Error::other("the desktop thread ended"))??;

        Ok(desktop)
    }

    /// Starts PROGRAM with ARGUMENTS, as one command line, on the hidden desktop.
    pub fn launch(&self, command: &OsStr) -> io::Result<u32> {
        let mut line = wide(command);
        let mut place = wide(OsStr::new(&format!("WinSta0\\{}", self.name)));

        // SAFETY: the structures are plain C data, zero-initialized and filled below.
        let mut startup = unsafe { std::mem::zeroed::<STARTUPINFOW>() };

        let mut process = unsafe { std::mem::zeroed::<PROCESS_INFORMATION>() };

        startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        startup.lpDesktop = place.as_mut_ptr();

        // SAFETY: LINE is a mutable terminated string; STARTUP names the desktop.
        let created = unsafe {
            CreateProcessW(
                std::ptr::null(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                // It may start others at once, so it joins the job before its first step.
                CREATE_SUSPENDED,
                std::ptr::null(),
                std::ptr::null(),
                &startup,
                &mut process,
            )
        };

        if created == 0 {
            return Err(io::Error::last_os_error());
        }

        let started = self.programs.assign_and_resume(process.dwProcessId);

        // SAFETY: both handles came from CreateProcessW and are closed once, and a program that
        // could not be held is ended before that.
        unsafe {
            if started.is_err() {
                TerminateProcess(process.hProcess, 1);
            }

            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
        }

        started?;

        Ok(process.dwProcessId)
    }

    /// The screen size windows on this desktop lay out for.
    pub fn size(&self) -> (u32, u32) {
        // SAFETY: GetSystemMetrics only reads.
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };

        (width.max(1) as u32, height.max(1) as u32)
    }

    /// The titles and places of the visible windows, the one on top first.
    pub fn windows(&self) -> io::Result<Vec<Window>> {
        self.on_desktop(|| {
            windows()
                .into_iter()
                .map(|(window, rect)| {
                    let width = (rect.right - rect.left).max(0) as u32;
                    let height = (rect.bottom - rect.top).max(0) as u32;

                    Window {
                        title: title(window),
                        app: String::new(),
                        x: rect.left,
                        y: rect.top,
                        width,
                        height,
                    }
                })
                .collect()
        })
    }

    /// A picture of the desktop: each visible window drawn where it is, the one on top last.
    pub fn capture(&self) -> io::Result<Frame> {
        let (width, height) = self.size();

        self.on_desktop(move || {
            let mut frame = Frame { width, height, pixels: vec![0; (width * height * 4) as usize] };

            for (window, rect) in windows().into_iter().rev() {
                draw(window, rect, &mut frame);
            }

            frame
        })
    }

    /// Clicks BUTTON at X, Y, twice when DOUBLE.
    ///
    /// Some toolkits, such as Tk, read whether a button is down from the keyboard state rather
    /// than from the message, so the button reads as held while the program takes the press.
    pub fn click(&self, x: i32, y: i32, button: Button, double: bool) -> io::Result<()> {
        self.on_desktop(move || {
            let Some((window, client)) = target(x, y) else {
                return Ok(());
            };

            let (down, up, flag, key) = match button {
                Button::Left => (WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON, LEFT_BUTTON),
                Button::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON, RIGHT_BUTTON),
            };

            post(window, WM_MOUSEMOVE, 0, client);
            press_and_release(window, client, (down, up), flag, key)?;

            if double && button == Button::Left {
                press_and_release(window, client, (WM_LBUTTONDBLCLK, up), flag, key)?;
            }

            Ok(())
        })?
    }

    /// Drags with the left button from X, Y to TO_X, TO_Y, within the window under the start.
    pub fn drag(&self, x: i32, y: i32, to_x: i32, to_y: i32) -> io::Result<()> {
        self.on_desktop(move || {
            let Some((window, start)) = target(x, y) else {
                return;
            };

            let mut end = POINT { x: to_x, y: to_y };

            // SAFETY: WINDOW is a live window of this desktop and END is valid.
            unsafe { ScreenToClient(window, &mut end) };

            post(window, WM_LBUTTONDOWN, MK_LBUTTON as WPARAM, start);
            post(window, WM_MOUSEMOVE, MK_LBUTTON as WPARAM, client(end));
            post(window, WM_LBUTTONUP, 0, client(end));
        })
    }

    /// Moves the pointer over X, Y.
    pub fn hover(&self, x: i32, y: i32) -> io::Result<()> {
        self.on_desktop(move || {
            if let Some((window, client)) = target(x, y) {
                post(window, WM_MOUSEMOVE, 0, client);
            }
        })
    }

    /// Scrolls the window under X, Y by AMOUNT notches, positive toward the top.
    pub fn scroll(&self, x: i32, y: i32, amount: i32) -> io::Result<()> {
        self.on_desktop(move || {
            if let Some((window, _)) = target(x, y) {
                let delta = (amount * 120) as i16 as u16 as usize;

                post(window, WM_MOUSEWHEEL, delta << 16, screen(x, y));
            }
        })
    }

    /// Presses the virtual key KEY in the focused window with MODIFIERS held down.
    ///
    /// A window message carries no modifiers: programs ask the keyboard state instead. Joining
    /// the window's input thread shares that state, so the modifiers read as held until the
    /// program has handled the key.
    pub fn key(&self, key: u16, modifiers: &[u16]) -> io::Result<()> {
        let modifiers = modifiers.to_vec();

        self.on_desktop(move || {
            let Some(window) = focused() else {
                return Ok(());
            };

            if modifiers.is_empty() {
                post_key(window, key, false);
                return Ok(());
            }

            let held = Held::press(window, &modifiers)?;

            // Ctrl+Alt is how layouts type AltGr characters, which arrive as plain key messages.
            let system = modifiers.contains(&ALT) && !modifiers.contains(&CONTROL);

            for modifier in &modifiers {
                post(window, down(system), *modifier as WPARAM, key_data(*modifier, false, system));
            }

            post_key(window, key, system);

            for modifier in modifiers.iter().rev() {
                post(window, up(system), *modifier as WPARAM, key_data(*modifier, true, system));
            }

            // Each key message may bring a character message, one round trip covers one, and
            // the first round only reaches the thread before it takes the first message.
            let posted = 2 * (modifiers.len() + 1);
            let rounds = 2 * posted + 1;

            let settled = settle(window, rounds);

            drop(held);
            settled
        })?
    }

    /// Types TEXT into the focused window.
    pub fn type_text(&self, text: &str) -> io::Result<()> {
        let units = text.encode_utf16().collect::<Vec<_>>();

        self.on_desktop(move || {
            if let Some(window) = focused() {
                for unit in units {
                    post(window, WM_CHAR, unit as WPARAM, 1);
                }
            }
        })
    }

    fn on_desktop<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> io::Result<T> {
        let (answer, answered) = channel();

        let jobs = self.jobs.as_ref().ok_or_else(|| io::Error::other("the desktop is closed"))?;

        jobs.send(Box::new(move || {
            let _ = answer.send(work());
        }))
        .map_err(|_| io::Error::other("the desktop thread ended"))?;

        answered.recv().map_err(|_| io::Error::other("the desktop thread ended"))
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // The programs go first, because a desktop stays for as long as one of them is on it.
        self.programs.terminate();

        drop(self.jobs.take());

        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }

        // SAFETY: the handle came from CreateDesktopW and is closed once, after its thread ended.
        unsafe {
            CloseDesktop(self.handle as HDESK);
        }
    }
}

/// The visible, not minimized top-level windows of this thread's desktop, the one on top first.
fn windows() -> Vec<(HWND, RECT)> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> i32 {
        // SAFETY: LIST is the vector `windows` passes, alive for the call.
        let list = unsafe { &mut *(list as *mut Vec<(HWND, RECT)>) };

        // SAFETY: WINDOW is one EnumDesktopWindows reports.
        let shown = unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 };

        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };

        // SAFETY: as above, and RECT is valid for the call.
        if shown && unsafe { GetWindowRect(window, &mut rect) } != 0 && rect.right > rect.left {
            list.push((window, rect));
        }

        TRUE
    }

    let mut list = Vec::new();

    // SAFETY: a null desktop means this thread's own; EACH reads LIST only during the call.
    unsafe {
        EnumDesktopWindows(std::ptr::null_mut(), Some(each), (&mut list as *mut Vec<_>) as LPARAM);
    }

    list
}

fn title(window: HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;

    let mut buffer = [0_u16; 512];

    // SAFETY: BUFFER holds the length given.
    let length = unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32) };

    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

/// Draws WINDOW at RECT into FRAME, clipped to its edges.
fn draw(window: HWND, rect: RECT, frame: &mut Frame) {
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);

    // SAFETY: the structure is plain C data, filled below.
    let mut info = unsafe { std::mem::zeroed::<BITMAPINFO>() };

    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;

    // SAFETY: a memory context for this screen, deleted below.
    let context = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };

    let mut bits = std::ptr::null_mut();

    // SAFETY: INFO describes a top-down 32-bit bitmap; BITS receives its pixels.
    let bitmap: HBITMAP = unsafe {
        CreateDIBSection(context, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0)
    };

    if context.is_null() || bitmap.is_null() || bits.is_null() {
        // SAFETY: each is deleted once when it was made.
        unsafe {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }

            if !context.is_null() {
                DeleteDC(context);
            }
        }

        return;
    }

    // SAFETY: CONTEXT and BITMAP are valid; the window draws itself into the selected bitmap.
    let drawn = unsafe {
        let previous = SelectObject(context, bitmap);
        let drawn = PrintWindow(window, context, PW_RENDERFULLCONTENT) != 0;

        SelectObject(context, previous);
        drawn
    };

    if drawn {
        // SAFETY: BITS holds WIDTH * HEIGHT 32-bit pixels while BITMAP lives.
        let source =
            unsafe { std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize) };

        for row in 0..height {
            let y = rect.top + row;

            if y < 0 || y >= frame.height as i32 {
                continue;
            }

            let left = rect.left.max(0);
            let right = rect.right.min(frame.width as i32);

            if left >= right {
                continue;
            }

            let from = ((row * width + (left - rect.left)) * 4) as usize;
            let to = ((y * frame.width as i32 + left) * 4) as usize;
            let length = ((right - left) * 4) as usize;

            frame.pixels[to..to + length].copy_from_slice(&source[from..from + length]);
        }
    }

    // SAFETY: both were made above and are deleted once.
    unsafe {
        DeleteObject(bitmap);
        DeleteDC(context);
    }
}

/// The deepest visible window under X, Y, with the point in its client coordinates.
fn target(x: i32, y: i32) -> Option<(HWND, LPARAM)> {
    let (top, rect) = windows()
        .into_iter()
        .find(|(_, rect)| x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom)?;

    let _ = rect;
    let mut window = top;

    loop {
        let mut point = POINT { x, y };

        // SAFETY: WINDOW is a live window of this desktop and POINT is valid.
        unsafe { ScreenToClient(window, &mut point) };

        // SAFETY: as above.
        let child = unsafe {
            ChildWindowFromPointEx(window, point, CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT)
        };

        if child.is_null() || child == window {
            return Some((window, client(point)));
        }

        window = child;
    }
}

/// The window with keyboard focus on this desktop: the top window's focused control.
fn focused() -> Option<HWND> {
    let (top, _) = windows().into_iter().next()?;

    // SAFETY: TOP is a live window; the thread ID only names its thread.
    let thread = unsafe { GetWindowThreadProcessId(top, std::ptr::null_mut()) };

    // SAFETY: the structure is plain C data, sized before the call.
    let mut info = unsafe { std::mem::zeroed::<GUITHREADINFO>() };

    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;

    // SAFETY: INFO is sized for the call.
    let read = unsafe { GetGUIThreadInfo(thread, &mut info) } != 0;

    Some(if read && !info.hwndFocus.is_null() { info.hwndFocus } else { top })
}

/// The virtual key that types CHARACTER on this keyboard layout, with the modifiers it needs.
pub fn key_for(character: char) -> Option<(u16, Vec<u16>)> {
    let mut units = [0_u16; 2];

    let [unit] = character.encode_utf16(&mut units) else {
        return None;
    };

    // SAFETY: VkKeyScanW only reads the layout.
    let scan = unsafe { VkKeyScanW(*unit) };

    if scan == -1 {
        return None;
    }

    let (key, state) = ((scan as u16) & 0xFF, ((scan as u16) >> 8) & 0xFF);

    let modifiers = [(1, SHIFT), (2, CONTROL), (4, ALT)]
        .into_iter()
        .filter(|(bit, _)| state & bit != 0)
        .map(|(_, modifier)| modifier)
        .collect();

    Some((key, modifiers))
}

/// Modifiers held in a window thread's keyboard state, released when dropped.
struct Held {
    own: u32,
    thread: u32,
    saved: [u8; 256],
}

impl Held {
    fn press(window: HWND, modifiers: &[u16]) -> io::Result<Self> {
        // SAFETY: WINDOW is a live window; the thread IDs only name threads.
        let (own, thread) = unsafe {
            (GetCurrentThreadId(), GetWindowThreadProcessId(window, std::ptr::null_mut()))
        };

        // SAFETY: both threads are on this desktop; detached again in Drop.
        if unsafe { AttachThreadInput(own, thread, TRUE) } == 0 {
            return Err(io::Error::last_os_error());
        }

        let mut saved = [0_u8; 256];

        // SAFETY: SAVED holds the 256 keys the call fills.
        if unsafe { GetKeyboardState(saved.as_mut_ptr()) } == 0 {
            let error = io::Error::last_os_error();

            // SAFETY: the threads were attached above and nothing was changed yet.
            unsafe { AttachThreadInput(own, thread, 0) };

            return Err(error);
        }

        let held = Self { own, thread, saved };

        let mut state = held.saved;

        for modifier in modifiers {
            state[*modifier as usize] |= 0x80;
        }

        // SAFETY: STATE holds 256 keys; the shared state now reads the modifiers as held.
        if unsafe { SetKeyboardState(state.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(held)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: SAVED is the state read before any change; then the threads part again.
        unsafe {
            SetKeyboardState(self.saved.as_ptr());
            AttachThreadInput(self.own, self.thread, 0);
        }
    }
}

/// Posts a button's DOWN message while KEY reads as held, and its UP message once released.
fn press_and_release(
    window: HWND,
    client: LPARAM,
    (down, up): (u32, u32),
    flag: u32,
    key: u16,
) -> io::Result<()> {
    let held = Held::press(window, &[key])?;

    post(window, down, flag as WPARAM, client);

    // One message, and a first round that only reaches the thread before it takes it.
    let settled = settle(window, 3);

    drop(held);
    settled?;

    post(window, up, 0, client);
    settle(window, 3)
}

/// Waits until WINDOW's thread has asked for its next message ROUNDS times, so the messages
/// posted before have been handled while the modifiers still read as held. A program that
/// waits in a loop taking only sent messages can still see the key after they are let go.
fn settle(window: HWND, rounds: usize) -> io::Result<()> {
    let deadline = Instant::now() + SETTLE;

    let mut left = rounds;

    while left > 0 {
        let mut answer = 0;

        // SAFETY: WM_NULL does nothing; the call returns once the thread takes sent messages.
        let sent = unsafe {
            SendMessageTimeoutW(window, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, PATIENCE_MS, &mut answer)
        };

        if sent != 0 {
            left -= 1;
            continue;
        }

        // A key such as Ctrl+W or Alt+F4 may close the window, which then took the key.
        // SAFETY: IsWindow only reads whether the handle still names a window.
        if unsafe { IsWindow(window) } == 0 {
            return Ok(());
        }

        // A busy program would read the key after the modifiers are let go, typing it plain.
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The program did not take the input in time; it may not have applied.",
            ));
        }

        std::thread::sleep(Duration::from_millis(100));
    }

    Ok(())
}

fn post_key(window: HWND, key: u16, system: bool) {
    post(window, down(system), key as WPARAM, key_data(key, false, system));
    post(window, up(system), key as WPARAM, key_data(key, true, system));
}

fn down(system: bool) -> u32 {
    if system { WM_SYSKEYDOWN } else { WM_KEYDOWN }
}

fn up(system: bool) -> u32 {
    if system { WM_SYSKEYUP } else { WM_KEYUP }
}

/// The details a keyboard sends with KEY: one repeat, its scan code, and the transition bits.
fn key_data(key: u16, released: bool, system: bool) -> LPARAM {
    // SAFETY: MapVirtualKeyW only reads the layout.
    let scan = unsafe { MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC) } & 0xFF;

    let mut data = 1 | scan << 16;

    if EXTENDED.contains(&key) {
        data |= 1 << 24;
    }

    if system {
        data |= 1 << 29;
    }

    if released {
        data |= 0b11 << 30;
    }

    data as i32 as LPARAM
}

fn post(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) {
    // SAFETY: posting only queues a message for WINDOW.
    unsafe {
        PostMessageW(window, message, wparam, lparam);
    }
}

fn client(point: POINT) -> LPARAM {
    ((point.y as u16 as u32) << 16 | point.x as u16 as u32) as LPARAM
}

fn screen(x: i32, y: i32) -> LPARAM {
    ((y as u16 as u32) << 16 | x as u16 as u32) as LPARAM
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}
