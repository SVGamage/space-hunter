//! Developer tasks: `cargo xtask <task>`.
//! Tasks: `fixtures create|destroy` (NTFS VHDX test disk). Planned: `bench`, `dist`.

mod fixtures;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["fixtures", "create"] => fixtures::create(),
        ["fixtures", "destroy"] => fixtures::destroy(),
        [] => eprintln!("usage: cargo xtask fixtures create|destroy"),
        other => {
            eprintln!("unknown task: {}", other.join(" "));
            std::process::exit(1);
        }
    }
}
