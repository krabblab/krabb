//! A real window on a hidden desktop: it shows in screenshots and takes typed text and key
//! combinations, while the person's own desktop never sees it.

#![cfg(windows)]

use std::time::{Duration, Instant};

use krabb_desktop::{CONTROL, Desktop, SHIFT};

#[test]
fn a_window_on_the_hidden_desktop_is_drawn_and_takes_text_and_combinations() {
    let name = format!("krabb-test-{}", std::process::id());
    let marker = std::env::temp_dir().join(format!("{name}.txt"));
    let _ = std::fs::remove_file(&marker);

    let desktop = Desktop::create(&name).unwrap();

    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $f = New-Object Windows.Forms.Form; $f.Text = '{name}'; \
         $f.KeyPreview = $true; \
         $t = New-Object Windows.Forms.TextBox; $f.Controls.Add($t); \
         $f.Add_KeyDown({{ if ($_.Control -and $_.KeyCode -eq 'S') {{ \
             Set-Content '{}' $t.Text; $f.Close() }} }}); \
         $f.Add_Shown({{ $t.Focus() }}); [void]$f.ShowDialog()",
        marker.display()
    );

    let command = format!("powershell.exe -NoProfile -Command \"{script}\"");

    desktop.launch(command.as_ref()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(60);

    let window = loop {
        let windows = desktop.windows().unwrap();

        if let Some(window) = windows.into_iter().find(|window| window.title == name) {
            break window;
        }

        assert!(Instant::now() < deadline, "the window never showed on the hidden desktop");
        std::thread::sleep(Duration::from_millis(250));
    };

    let frame = desktop.capture().unwrap();
    let row = (window.y + window.height as i32 / 2).max(0) as u32;
    let start = ((row * frame.width + window.x.max(0) as u32) * 4) as usize;

    let drawn =
        frame.pixels[start..start + window.width as usize * 4].iter().any(|byte| *byte != 0);

    assert!(drawn, "the window drew nothing into the screenshot");

    // The text box types a capital only if Shift reads as held, and the form saves only on
    // Ctrl+S, so the saved text shows both the typing and the held modifiers.
    desktop.type_text("hi").unwrap();
    desktop.key(0x41, &[SHIFT]).unwrap();
    desktop.key(0x53, &[CONTROL]).unwrap();

    while !marker.exists() {
        assert!(Instant::now() < deadline, "Ctrl+S never reached the window");

        std::thread::sleep(Duration::from_millis(250));
    }

    std::thread::sleep(Duration::from_millis(250));

    let saved = std::fs::read_to_string(&marker).unwrap();

    let _ = std::fs::remove_file(&marker);

    assert_eq!(saved.trim(), "hiA", "Shift did not reach the typed key");
}
