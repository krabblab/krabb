# Computer Plugin

The computer plugin provides bounded pointer, keyboard, window-list, and
screenshot tools. By default every operating system runs the session on an
isolated desktop the person never sees: an X11 session owned by the plugin on
Linux, a hidden desktop on Windows, and a dedicated account's own session on
macOS. Each can instead control the signed-in desktop after explicit operator
opt-in and, on macOS and Windows, OS permission grants.

## Table Of Contents

- [Platform Modes](#platform-modes)
- [Session And Safety](#session-and-safety)
- [Tools](#tools)
- [Example](#example)
- [Development And Verification](#development-and-verification)

## Platform Modes

### Linux Isolated Desktop

Install Xvfb, `xauth`, `xdotool`, and ImageMagick's `import`. Configure a
dedicated display number and isolated mode:

```sh
export KRABB_COMPUTER_DISPLAY=:99
export KRABB_COMPUTER_MODE=isolated
```

The plugin starts a fixed 1280 by 720 Xvfb screen with TCP listening disabled
and a private Xauthority cookie. It never connects to the user's ambient
`DISPLAY`. `KRABB_XVFB` can select a nonstandard Xvfb path. To start one fixed
application in the session, configure its absolute executable path and optional
JSON argument array with `KRABB_COMPUTER_STARTUP` and
`KRABB_COMPUTER_STARTUP_ARGS`. The model cannot choose or change that command.

### Linux Real Desktop

To let Krabb drive the person's own X11 desktop instead, opt in explicitly and
name its display; Krabb uses `XAUTHORITY`, or `~/.Xauthority`, to reach it:

```bash
export KRABB_COMPUTER_MODE=interactive
export KRABB_COMPUTER_ALLOW_HOST_CONTROL=1
export KRABB_COMPUTER_DISPLAY=:0
```

The session then moves the real pointer and types into the real windows, so it
sees whatever the signed-in person sees.

### Windows Isolated Desktop

Windows runs the session on a hidden desktop of its own, which the signed-in
person never sees and whose input never reaches theirs:

```powershell
$env:KRABB_COMPUTER_MODE = 'isolated'
```

`KRABB_COMPUTER_STARTUP` and `KRABB_COMPUTER_STARTUP_ARGS` start one program on
it, as on Linux. Screenshots draw each window into one picture, and clicks,
scrolls, keys, and text reach the window under the point as window messages.
Key combinations such as `ctrl+s` or `alt+f4` hold their modifiers in the
program's keyboard state while it handles the key. Most ordinary programs work;
ones that read raw input or draw only through the GPU may not, since full
parity would need a second Windows session or a virtual machine. Toolkits that
follow the real cursor, such as Tk, see the press but may not activate a button,
because nothing moves the cursor on the hidden desktop. Windows key
shortcuts belong to the shell, which the hidden desktop does not run, so `win`
combinations are refused.

### macOS Isolated Desktop

On macOS the plugin needs macOS 12.3 or later, whose ScreenCaptureKit it links for screen
capture.

macOS runs the session in the login session of a dedicated account, reached
through Screen Sharing on this Mac. Logging in that way starts the account's own
session off screen, so the signed-in person's desktop never shows it and never
receives its input. Set it up once:

1. As an administrator, run the plugin's desktop setup. It creates the
   `krabb-desktop` account when missing (asking for its password), skips the
   account's first sign-in screens, and installs a helper that starts with the
   account's session:

   ```sh
   bin="$HOME/Library/Application Support/Krabb/plugins/computer/bin"
   sudo "$bin/krabb-plugin-computer" desktop-setup
   ```

   Pass `--account <name>` for another account, and `--owner <name>` when the
   account that runs Krabb is not the one using sudo.
2. Turn on Screen Sharing in System Settings, General, Sharing, and allow access
   only for that account and anyone else who needs it. macOS lets only a person
   do this on a real Mac, since System Integrity Protection guards its privacy
   permissions.
3. Run `krabb computer setup` to save the account name and its password, which
   Krabb keeps with its other secrets, and select isolated mode:

```sh
export KRABB_COMPUTER_MODE=isolated
```

The plugin connects only to Screen Sharing on `127.0.0.1`, and Apple's login
encrypts the password. Screen Sharing itself also listens on the network, so
keep the macOS firewall on or restrict access to trusted hosts. Screenshots,
clicks, drags, scrolling, keys, and key combinations such as `cmd+space` work.
The helper lists the session's windows for `computer_windows` and starts
`KRABB_COMPUTER_STARTUP` there, as on Linux. It answers only the account that
ran the setup, and the plugin talks only to a helper running as the desktop
account. Window titles need Screen Recording for the helper, granted once in the
desktop account's own session; without it, each window shows its program's
name. After a plugin update, run the desktop setup again so the helper matches.

### macOS And Windows Interactive Desktop

Set both explicit opt-in settings before starting the plugin:

```sh
export KRABB_COMPUTER_MODE=interactive
export KRABB_COMPUTER_ALLOW_HOST_CONTROL=1
```

In PowerShell, set the equivalent process environment variables with:

```powershell
$env:KRABB_COMPUTER_MODE = 'interactive'
$env:KRABB_COMPUTER_ALLOW_HOST_CONTROL = '1'
```

Grant the required operating-system permissions for accessibility/input and
screen recording. macOS may require restarting the plugin after changing
privacy permissions. Windows desktop access depends on the logged-in session
and local security policy. Interactive mode requires a logged-in interactive
user session; Windows services, session 0, secure desktops, and elevation
prompts are outside the supported control surface. On both platforms, the mode
can see and control the signed-in desktop; it is not a virtual or isolated
desktop. The Linux startup-application settings are not supported in this mode.

## Session And Safety

`computer_open` returns an opaque session ID. Every later operation must
include that ID and the trusted Krabb session must still own it. Only one
session can own the desktop at a time, and sessions expire after ten idle
minutes, or `limits.idle_minutes`. Missing or mismatched mode settings disable access.

A virtual display is not a process, filesystem, or network sandbox. Run Krabb
with the operating-system sandbox and network restrictions appropriate to the
deployment. Treat all screen content as untrusted input. Text or prompts shown
by an application cannot grant permission for keyboard or pointer actions;
Krabb's host approval policy still applies.

## Tools

- `computer_open` claims the configured desktop for the trusted Krabb session.
- `computer_close` releases the session.
- `computer_displays` reports the primary display dimensions.
- `computer_windows` lists up to 64 visible window titles and bounded screen
  bounds.
- `computer_screenshot` returns a bounded PNG or JPEG image observation.
- `computer_move`, `computer_click`, `computer_double_click`, and
  `computer_drag` perform pointer actions.
- `computer_scroll`, `computer_keypress`, and `computer_type` perform input
  actions.

`computer_keypress` supports function keys F1 through F12. Higher function keys
are rejected.

Screenshots are limited to 4 MiB and remain temporary model context. Input calls
use Krabb's normal approval policy.

## Example

An agent claims the desktop, observes it, acts, and checks the updated screen:

```text
computer_open → computer_screenshot → computer_click → computer_screenshot
```

Pass the returned `session_id` to each later call. A screenshot fails unless the
calling Krabb session owns the open desktop.

## Development And Verification

```sh
cargo test --locked -p krabb-plugin-computer
```

Linux tests cover schemas, input bounds, Xvfb startup, session ownership, and
idle cleanup with controlled process fixtures. The Linux integration test uses
a disposable authenticated Xvfb display and a small local Tk application:

```sh
cargo build --locked -p krabb-plugin-computer
KRABB_COMPUTER_PLUGIN="$PWD/target/debug/krabb-plugin-computer" \
  python3 krabb-plugins/computer/tests/integration.py
```

The `krabb-desktop` library's tests cover the Screen Sharing client against a
local fake server and the session helper's channel on every Unix system, and the
Windows hidden desktop, typed text, and key combinations on Windows. The macOS
CI job runs the desktop setup, logs in to the dedicated account's own session on
the runner, checks that the startup program's window is listed, captures the
session, and checks that a key combination changes it. The
interactive backends that control the signed-in desktop compile in the native
workspace matrix and still need manual checks on deployments that opt into host
control. See
[`COMPATIBILITY.md`](../../COMPATIBILITY.md) for the operating-system
functional checks.
