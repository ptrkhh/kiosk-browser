//! RT-13's stand-in for `kiosk-main`. Every start takes the first line of `script.txt` in the
//! `--config <dir>` the launcher passes, writes its own arguments to `starts.txt` there, and
//! ends with the exit code on that line.

use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = args.iter().position(|a| a == "--config").expect("--config");
    let dir = std::path::Path::new(&args[at + 1]);

    let script = std::fs::read_to_string(dir.join("script.txt")).expect("script.txt");
    let (code, rest) = script
        .split_once('\n')
        .expect("one more line in script.txt");
    std::fs::write(dir.join("script.txt"), rest).expect("write script.txt");

    let mut starts = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("starts.txt"))
        .expect("starts.txt");
    writeln!(starts, "{}", args.join(" ")).expect("write starts.txt");

    std::process::exit(code.parse().expect("an exit code"));
}
