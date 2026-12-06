//! Test fixture: `run-command("spin")` loops forever; `escape` tries to read
//! outside the folder; `alloc` tries to allocate past the memory limit.

wit_bindgen::generate!({
    world: "extension",
    path: "../../../../../sdk/wit",
});

use ember::plugin::host;
use exports::ember::plugin::plugin::{Command, Guest};

struct Spin;

impl Guest for Spin {
    fn activate() -> Vec<Command> {
        vec![Command { id: "spin".into(), title: "Spin".into() }]
    }

    fn run_command(id: String) -> Result<(), String> {
        match id.as_str() {
            "spin" => {
                let mut x: u64 = 0;
                loop {
                    x = std::hint::black_box(x.wrapping_add(1));
                }
            }
            "escape" => host::read_file("../outside.txt").map(|_| ()),
            "alloc" => {
                let v: Vec<u8> = vec![1; 200 << 20];
                host::log(&format!("allocated {}", std::hint::black_box(v).len()));
                Ok(())
            }
            other => Err(format!("unknown {other}")),
        }
    }

    fn active_file_changed(_: Option<String>) {}
}

export!(Spin);
