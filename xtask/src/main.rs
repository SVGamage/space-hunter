//! Developer tasks: `cargo xtask <task>`.
//! Planned tasks: `fixtures` (build NTFS VHDX test disks), `bench`, `dist`.

fn main() {
    let task = std::env::args().nth(1);
    match task.as_deref() {
        None => eprintln!("usage: cargo xtask <task>"),
        Some(other) => {
            eprintln!("unknown task: {other}");
            std::process::exit(1);
        }
    }
}
