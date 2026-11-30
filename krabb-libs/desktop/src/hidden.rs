use std::{
    ffi::OsStr,
    io,
    os::windows::ffi::OsStrExt,
    sync::mpsc::{Receiver, Sender, channel},
    thread::JoinHandle,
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
        Threading::{CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW},
    },
    UI::WindowsAndMessaging::{
        CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT, ChildWindowFromPointEx, GUITHREADINFO,
        GetGUIThreadInfo, GetSystemMetrics, GetWindowRect, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, PW_RENDERFULLCONTENT, PostMessageW, SM_CXSCREEN, SM_CYSCREEN, WM_CHAR,
        WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
        WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
    },
};

/// The flags a button message carries for the button held down.
const MK_LBUTTON: u32 = 0x1;
const MK_RBUTTON: u32 = 0x2;

/// Every right on the desktop for the account that makes it, which no one else holds.
const DESKTOP_RIGHTS: u32 = 0x01FF | 0x000F_0000;

/// The mouse button a click uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// A window on the desktop, where it is on screen.
pub struct Window {
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A picture of the desktop, as rows of BGRA pixels from the top.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

type Job = Box<dyn FnOnce() + Send>;

/// A hidden desktop and the thread that works on it, since a thread reaches the windows of the
/// desktop it is on.
pub struct Desktop {
    name: String,
    handle: usize,
    jobs: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
}

impl Desktop {
    /// Makes the hidden desktop NAME, which only this account may open.
    pub fn create(name: &str) -> io::Result<Self> {
        let wide = wide(OsStr::new(name));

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

        let desktop =
            Self { name: name.to_owned(), handle, jobs: Some(jobs), worker: Some(worker) };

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
                0,
                std::ptr::null(),
                std::ptr::null(),
                &startup,
                &mut process,
            )
        };

        if created == 0 {
            return Err(io::Error::last_os_error());
        }

        // SAFETY: both handles came from CreateProcessW and are closed once.
        unsafe {
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
        }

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

                    Window { title: title(window), x: rect.left, y: rect.top, width, height }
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
    pub fn click(&self, x: i32, y: i32, button: Button, double: bool) -> io::Result<()> {
        self.on_desktop(move || {
            let Some((window, client)) = target(x, y) else {
                return;
            };

            let (down, up, held) = match button {
                Button::Left => (WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON),
                Button::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON),
            };

            post(window, WM_MOUSEMOVE, 0, client);
            post(window, down, held as WPARAM, client);
            post(window, up, 0, client);

            if double && button == Button::Left {
                post(window, WM_LBUTTONDBLCLK, held as WPARAM, client);
                post(window, up, 0, client);
            }
        })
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

    /// Presses the virtual key KEY in the focused window.
    pub fn key(&self, key: u16) -> io::Result<()> {
        self.on_desktop(move || {
            if let Some(window) = focused() {
                post(window, WM_KEYDOWN, key as WPARAM, 1);
                post(window, WM_KEYUP, key as WPARAM, 0xC000_0001_u32 as LPARAM);
            }
        })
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
