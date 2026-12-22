//! Windowless launcher: runs the sibling sentio-cli.exe with the same arguments and
//! no console window. Used by the Start Menu shortcut and the login autostart.
#![windows_subsystem = "windows"]

use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn main() {
    let Ok(me) = std::env::current_exe() else { return };
    let exe = me.with_file_name("sentio-cli.exe");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = if args.is_empty() { vec!["open".to_string()] } else { args };
    if let Ok(mut child) = std::process::Command::new(exe).args(&args).creation_flags(CREATE_NO_WINDOW).spawn() {
        let _ = child.wait();
    }
}
