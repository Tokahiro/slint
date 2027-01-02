// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

// cSpell: ignore KEYUP LCONTROL LMENU lparam LSHIFT MAPVK PCWSTR RMENU

//! Keys of a German and a Russian keyboard give the text that Windows' own text fields get.

#[cfg(target_os = "windows")]
mod windows_only {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::Duration;

    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::WinitWindowAccessor;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_KEYUP};
    use windows::core::{PCWSTR, w};

    slint::slint! {
        #[edition = "1.19"]
        export component App inherits Window {
            width: 100px;
            height: 100px;
            forward-focus: scope;
            callback pressed(event: KeyEvent);
            callback released(event: KeyEvent);
            scope := FocusScope {
                key-pressed(event) => {
                    root.pressed(event);
                    accept
                }
                key-released(event) => {
                    root.released(event);
                    accept
                }
            }
        }
    }

    const GERMAN: PCWSTR = w!("00000407");
    const RUSSIAN: PCWSTR = w!("00000419");
    const GREEK: PCWSTR = w!("00000408");

    /// Scan codes, which name a key by its place. An extended key has `EXTENDED` added.
    const EXTENDED: u32 = 0x100;
    const SHIFT: u32 = 0x2a;
    const CTRL: u32 = 0x1d;
    const ALT: u32 = 0x38;
    const ALT_GR: u32 = EXTENDED | 0x38;
    const SPACE: u32 = 0x39;
    const DIGIT_2: u32 = 0x03;
    const Q: u32 = 0x10;
    const E: u32 = 0x12;
    const V: u32 = 0x2f;
    /// `^`, a dead key.
    const CIRCUMFLEX: u32 = 0x29;
    /// `´`, and `` ` `` with Shift, both dead keys.
    const ACUTE: u32 = 0x0d;

    struct Case {
        layout: PCWSTR,
        /// The keys pressed one after the other, each with the modifiers held.
        presses: &'static [(&'static [u32], u32)],
        /// The texts the window gets, each with `Ctrl+` and `Alt+` before it where they count.
        expected: &'static [&'static str],
    }

    const CASES: &[Case] = &[
        // The first key has winit read the layout, which forgets a dead key.
        Case { layout: GERMAN, presses: &[(&[], E)], expected: &["e"] },
        Case { layout: GERMAN, presses: &[(&[], SPACE)], expected: &[" "] },
        Case { layout: GERMAN, presses: &[(&[], CIRCUMFLEX), (&[], SPACE)], expected: &["^"] },
        Case { layout: GERMAN, presses: &[(&[], ACUTE), (&[], SPACE)], expected: &["´"] },
        Case { layout: GERMAN, presses: &[(&[SHIFT], ACUTE), (&[], SPACE)], expected: &["`"] },
        Case { layout: GERMAN, presses: &[(&[], CIRCUMFLEX), (&[], E)], expected: &["ê"] },
        Case { layout: GERMAN, presses: &[(&[], CIRCUMFLEX), (&[], DIGIT_2)], expected: &["^2"] },
        Case {
            layout: GERMAN,
            presses: &[(&[], CIRCUMFLEX), (&[], CIRCUMFLEX)],
            expected: &["^^"],
        },
        Case { layout: GERMAN, presses: &[(&[CTRL, ALT_GR], Q)], expected: &["@"] },
        Case { layout: GERMAN, presses: &[(&[CTRL, ALT_GR], V)], expected: &[] },
        Case { layout: GERMAN, presses: &[(&[CTRL, ALT], V)], expected: &["Ctrl+Alt+v"] },
        Case { layout: GERMAN, presses: &[(&[CTRL], V)], expected: &["Ctrl+v"] },
        Case { layout: RUSSIAN, presses: &[(&[], V)], expected: &["м"] },
        Case { layout: RUSSIAN, presses: &[(&[CTRL], V)], expected: &["Ctrl+v"] },
        Case { layout: GREEK, presses: &[(&[], Q)], expected: &[";"] },
        Case { layout: GREEK, presses: &[(&[CTRL], Q)], expected: &["Ctrl+q"] },
    ];

    fn post(window: HWND, layout: HKL, key: u32, down: bool) {
        let extended = key & EXTENDED != 0;
        let code = key & 0xff;
        let virtual_key = unsafe { MapVirtualKeyExW(code, MAPVK_VSC_TO_VK, Some(layout)) };
        let (message, flags) = if down { (WM_KEYDOWN, 1) } else { (WM_KEYUP, 0xc000_0001u32) };
        let lparam = flags | code << 16 | u32::from(extended) << 24;
        unsafe {
            PostMessageW(
                Some(window),
                message,
                WPARAM(virtual_key as usize),
                LPARAM(lparam as isize),
            )
        }
        .unwrap();
    }

    /// Has Windows take exactly `modifiers` for held.
    fn hold(modifiers: &[u32]) {
        let mut state = [0u8; 256];
        for modifier in modifiers {
            let virtual_keys = match *modifier {
                SHIFT => [VK_SHIFT, VK_LSHIFT],
                CTRL => [VK_CONTROL, VK_LCONTROL],
                ALT => [VK_MENU, VK_LMENU],
                ALT_GR => [VK_MENU, VK_RMENU],
                other => panic!("{other:#x} is no modifier"),
            };
            for virtual_key in virtual_keys {
                state[usize::from(virtual_key.0)] = 0x80;
            }
        }
        unsafe { SetKeyboardState(&state) }.unwrap();
    }

    /// Whether `text` is the one Slint gives a modifier key.
    fn is_modifier(text: &str) -> bool {
        text.chars().all(|c| ('\u{10}'..='\u{18}').contains(&c))
    }

    pub fn run() {
        slint::BackendSelector::new().backend_name("winit".into()).select().unwrap();
        let app = App::new().unwrap();

        let typed = Rc::new(RefCell::new(Vec::new()));
        let down = Rc::new(RefCell::new(Vec::new()));
        let unmatched_releases = Rc::new(RefCell::new(Vec::new()));
        app.on_released({
            let down = down.clone();
            let unmatched_releases = unmatched_releases.clone();
            move |event| {
                if is_modifier(&event.text) {
                    return;
                }
                let mut down = down.borrow_mut();
                match down.iter().position(|text| *text == event.text) {
                    Some(index) => drop(down.remove(index)),
                    None => unmatched_releases.borrow_mut().push(event.text),
                }
            }
        });
        app.on_pressed({
            let typed = typed.clone();
            let down = down.clone();
            move |event| {
                if is_modifier(&event.text) {
                    return;
                }
                down.borrow_mut().push(event.text.clone());
                let control = if event.modifiers.control { "Ctrl+" } else { "" };
                let alt = if event.modifiers.alt { "Alt+" } else { "" };
                typed.borrow_mut().push(format!("{control}{alt}{}", event.text));
            }
        });
        app.show().unwrap();

        // Windows queues a key's character behind the messages already posted,
        // so the key's release waits for a tick of its own.
        #[derive(Clone, Copy)]
        enum Step {
            Modifiers,
            Press,
            Release,
        }
        let steps: Vec<_> = CASES
            .iter()
            .enumerate()
            .flat_map(|(case, c)| c.presses.iter().map(move |press| (case, c.layout, press)))
            .flat_map(|press| {
                [Step::Modifiers, Step::Press, Step::Release].map(|step| (press, step))
            })
            .collect();
        let results = Rc::new(RefCell::new(vec![Vec::new(); CASES.len()]));
        let next = Cell::new(0usize);
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(50), {
            let results = results.clone();
            let app = app.as_weak();
            move || {
                let index = next.replace(next.get() + 1);
                if let Some(((case, ..), _)) = index.checked_sub(1).map(|last| steps[last]) {
                    results.borrow_mut()[case].append(&mut typed.borrow_mut());
                }
                let Some(((_, layout, (modifiers, key)), step)) = steps.get(index).copied() else {
                    slint::quit_event_loop().unwrap();
                    return;
                };
                let window = app
                    .unwrap()
                    .window()
                    .with_winit_window(|window| match window.window_handle().unwrap().as_raw() {
                        RawWindowHandle::Win32(handle) => HWND(handle.hwnd.get() as _),
                        other => panic!("{other:?} is no window of Windows"),
                    })
                    .expect("the window is shown");
                let layout = unsafe { LoadKeyboardLayoutW(layout, KLF_ACTIVATE) }.unwrap();
                match step {
                    Step::Modifiers => {
                        hold(modifiers);
                        modifiers.iter().for_each(|key| post(window, layout, *key, true));
                    }
                    Step::Press => post(window, layout, *key, true),
                    Step::Release => {
                        post(window, layout, *key, false);
                        hold(&[]);
                        modifiers.iter().for_each(|key| post(window, layout, *key, false));
                    }
                }
            }
        });
        slint::run_event_loop().unwrap();

        let mut wrong: Vec<_> = CASES
            .iter()
            .zip(results.borrow().iter())
            .filter(|(case, typed)| case.expected != typed.as_slice())
            .map(|(case, typed)| {
                format!("{:x?}: expected {:?}, got {typed:?}", case.presses, case.expected)
            })
            .collect();
        if !down.borrow().is_empty() || !unmatched_releases.borrow().is_empty() {
            wrong.push(format!(
                "pressed and never released: {:?}, released and never pressed: {:?}",
                down.borrow(),
                unmatched_releases.borrow()
            ));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

fn main() {
    #[cfg(target_os = "windows")]
    windows_only::run();
}
