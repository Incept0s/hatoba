# egui-winit (vendored)

Copy of egui-winit 0.36.2 with one addition in `src/lib.rs`: every winit
keyboard event is also recorded in the public `RAW_KEYS` queue.

egui reports numeric keypad keys as the corresponding main keys and has no
key codes for Scroll Lock, Pause and Print Screen.  Hatoba (like Tera Term) needs all of
them (application keypad mode, KEYBOARD.CNF scan codes), so the terminal
window reads the raw events.  Nothing else is changed.

egui-winit is dual-licensed MIT OR Apache-2.0 by the egui authors; this copy
is used under MIT (`LICENSE-MIT`, from the egui repository).
